//! Native ChooseFontW picker and per-string GDI glyph fallback.
//! No font files are shipped; Windows installed fonts are used only.
use crate::config::valid_font;
use crate::i18n::Language;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
// DrawTextW and DT_* flags are already included by Win32::Graphics::Gdi::* above.

// Keep the Win32 common-dialog dependency separate from windows-sys feature versions.
// Layout precisely matches CHOOSEFONTW in commdlg.h; unused callback fields are null.
#[repr(C)]
struct ChooseFontWParams {
    l_struct_size: u32,
    hwnd_owner: HWND,
    hdc: HDC,
    lp_log_font: *mut LOGFONTW,
    i_point_size: i32,
    flags: u32,
    rgb_colors: u32,
    l_cust_data: isize,
    lpfn_hook: *const c_void,
    lp_template_name: *const u16,
    h_instance: HINSTANCE,
    lpsz_style: *mut u16,
    n_font_type: u16,
    n_size_min: i32,
    n_size_max: i32,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    #[link_name = "ChooseFontW"]
    fn choose_font_w(data: *mut ChooseFontWParams) -> i32;
}

const CF_SCREENFONTS: u32 = 0x0000_0001;
const CF_INITTOLOGFONTSTRUCT: u32 = 0x0000_0040;
const CF_FORCEFONTEXIST: u32 = 0x0001_0000;
const CF_NOSIZESEL: u32 = 0x0020_0000;
const CF_NOSTYLESEL: u32 = 0x0010_0000;
const CF_NOVERTFONTS: u32 = 0x0100_0000;

/// Open the real Windows installed-font picker. Taskbar size has a separate menu.
/// Cancellation leaves the current setting unchanged.
pub(super) fn choose_installed_font(owner: HWND, current: &str, language: Language) -> Option<String> {
    let mut lf: LOGFONTW = unsafe { zeroed() };
    lf.lfHeight = -14;
    lf.lfCharSet = DEFAULT_CHARSET as u8;
    let face = if current == "Auto" { language.preferred_font() } else { current };
    for (slot, ch) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *slot = ch;
    }
    let mut params = ChooseFontWParams {
        l_struct_size: size_of::<ChooseFontWParams>() as u32,
        hwnd_owner: owner,
        hdc: null_mut(),
        lp_log_font: &mut lf,
        i_point_size: 0,
        flags: CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_FORCEFONTEXIST |
               CF_NOSIZESEL | CF_NOSTYLESEL | CF_NOVERTFONTS,
        rgb_colors: 0,
        l_cust_data: 0,
        lpfn_hook: null(),
        lp_template_name: null(),
        h_instance: null_mut(),
        lpsz_style: null_mut(),
        n_font_type: 0,
        n_size_min: 0,
        n_size_max: 0,
    };
    if unsafe { choose_font_w(&mut params) } == 0 {
        return None;
    }
    let end = lf.lfFaceName.iter().position(|&ch| ch == 0).unwrap_or(lf.lfFaceName.len());
    let result = String::from_utf16(&lf.lfFaceName[..end]).ok()?;
    valid_font(&result).then_some(result)
}

fn create_font(name: &str, px: u8) -> HFONT {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateFontW(
            -(px as i32), 0, 0, 0, FW_NORMAL as i32,
            0, 0, 0, DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32, DEFAULT_PITCH as u32, name.as_ptr(),
        )
    }
}

/// A small reusable font set per paint. Rejects fonts missing a glyph, then
/// tries script-appropriate Windows fonts and optional Noto fonts (if installed).
/// Windows GDI still performs its native font-linking for mixed-script strings.
pub(super) struct FontPool {
    fonts: Vec<HFONT>,
}

impl FontPool {
    pub(super) fn new(chosen: &str, lang: Language, px: u8) -> Self {
        let primary = if chosen == "Auto" { lang.preferred_font() } else { chosen };
        let fallback = [
            primary, lang.preferred_font(), "Segoe UI", "Microsoft YaHei UI",
            "Microsoft JhengHei UI", "Yu Gothic UI", "Malgun Gothic",
            "Noto Sans CJK SC", "Noto Sans CJK TC", "Noto Sans CJK JP",
            "Noto Sans CJK KR", "Arial Unicode MS",
        ];
        let mut seen = std::collections::HashSet::new();
        let fonts = fallback.into_iter()
            .filter(|name| seen.insert(name.to_ascii_lowercase()))
            .map(|name| create_font(name, px))
            .filter(|font| !font.is_null())
            .collect();
        Self { fonts }
    }

    fn choose(&self, dc: HDC, utf16: &[u16]) -> Option<HFONT> {
        if utf16.is_empty() { return self.fonts.first().copied(); }
        let mut glyphs = vec![0u16; utf16.len()];
        for &font in &self.fonts {
            unsafe {
                let previous = SelectObject(dc, font as HGDIOBJ);
                if previous.is_null() || previous as isize == -1 { continue; }
                let count = GetGlyphIndicesW(
                    dc, utf16.as_ptr(), utf16.len() as i32, glyphs.as_mut_ptr(),
                    0x0000_0001, // GGI_MARK_NONEXISTING_GLYPHS
                );
                SelectObject(dc, previous);
                if count != u32::MAX && !glyphs.iter().any(|&glyph| glyph == 0xffff) {
                    return Some(font);
                }
            }
        }
        self.fonts.first().copied() // Native GDI font linking remains the last fallback.
    }

    pub(super) fn draw(&self, dc: HDC, value: &str, area: &mut RECT, alignment: u32) {
        if area.right <= area.left { return; }
        let utf16: Vec<u16> = value.encode_utf16().collect();
        if utf16.is_empty() { return; }
        unsafe {
            let font = self.choose(dc, &utf16);
            let old = font.map(|f| SelectObject(dc, f as HGDIOBJ));
            DrawTextW(dc, utf16.as_ptr(), utf16.len() as i32, area,
                alignment | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            if let Some(old) = old {
                if !old.is_null() && old as isize != -1 { SelectObject(dc, old); }
            }
        }
    }
}

impl Drop for FontPool {
    fn drop(&mut self) {
        for font in self.fonts.drain(..) {
            unsafe { DeleteObject(font as HGDIOBJ); }
        }
    }
}
