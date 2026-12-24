//! Small retained GDI drawing surface. No render loop and no per-frame GDI allocation.
use crate::config::{Settings, Theme};
use crate::i18n::{Language, tr, Key};
use crate::formatting::{format_bytes, format_percent, format_rate};
use crate::model::Snapshot;
use std::collections::VecDeque;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy)]
pub(super) struct GraphPoint {
    pub down: Option<f64>,
    pub up: Option<f64>,
}

pub(super) fn scale(value: i32, dpi: u32) -> i32 {
    ((i64::from(value) * i64::from(dpi.clamp(48, 768)) + 48) / 96) as i32
}

pub(super) fn logical_size(settings: &Settings) -> (i32, i32) {
    if settings.compact {
        (360, 54)
    } else if settings.show_graph {
        (360, 256)
    } else {
        (360, 208)
    }
}

#[derive(Clone, Copy)]
struct Colors {
    background: u32,
    panel: u32,
    text: u32,
    muted: u32,
    border: u32,
    down: u32,
    up: u32,
    warning: u32,
}

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

impl Colors {
    fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                background: rgb(18, 24, 31),
                panel: rgb(27, 35, 44),
                text: rgb(232, 239, 245),
                muted: rgb(148, 165, 180),
                border: rgb(46, 61, 74),
                down: rgb(77, 226, 193),
                up: rgb(129, 186, 255),
                warning: rgb(255, 191, 111),
            },
            Theme::Light => Self {
                background: rgb(245, 248, 250),
                panel: rgb(232, 239, 243),
                text: rgb(28, 43, 53),
                muted: rgb(83, 105, 119),
                border: rgb(198, 211, 220),
                down: rgb(0, 121, 102),
                up: rgb(25, 100, 184),
                warning: rgb(166, 84, 0),
            },
        }
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl Surface {
    fn new(destination: HDC, width: i32, height: i32) -> Option<Self> {
        // SAFETY: destination comes from BeginPaint. Owned handles are released on every failure.
        unsafe {
            let dc = CreateCompatibleDC(destination);
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(destination, width, height);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous,
                width,
                height,
            })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: restore the original object before deleting the owned bitmap/DC.
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Fonts {
    dpi: u32,
    language: Language,
    title: HFONT,
    large: HFONT,
    normal: HFONT,
    small: HFONT,
    compact: HFONT,
}

impl Fonts {
    fn new(dpi: u32, language: Language) -> Self {
        fn make(height: i32, weight: i32, dpi: u32, language: Language) -> HFONT {
            // SAFETY: the fixed NUL-terminated face name lives for the duration of the call.
            unsafe {
                CreateFontW(
                    -scale(height, dpi),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    DEFAULT_PITCH as u32,
                    super::wide(language.preferred_font()).as_ptr(),
                )
            }
        }
        Self {
            dpi,
            language,
            title: make(14, 600, dpi, language),
            large: make(22, 600, dpi, language),
            normal: make(13, 500, dpi, language),
            small: make(11, 400, dpi, language),
            compact: make(13, 600, dpi, language),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [
            self.title,
            self.large,
            self.normal,
            self.small,
            self.compact,
        ] {
            if !font.is_null() {
                // SAFETY: text() always restores the previous selected font.
                unsafe {
                    DeleteObject(font);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Renderer {
    surface: Option<Surface>,
    fonts: Option<Fonts>,
}

impl Renderer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        destination: HDC,
        client: RECT,
        dpi: u32,
        settings: &Settings,
        snapshot: &Snapshot,
        history: &VecDeque<GraphPoint>,
        paused: bool,
        local_error: Option<&str>,
    ) {
        let width = client.right - client.left;
        let height = client.bottom - client.top;
        if width <= 0 || height <= 0 || destination.is_null() {
            return;
        }
        if self
            .surface
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height)
        {
            self.surface = Surface::new(destination, width, height);
        }
        if self.fonts.as_ref().is_none_or(|fonts| fonts.dpi != dpi || fonts.language != settings.language) {
            self.fonts = Some(Fonts::new(dpi, settings.language));
        }
        let dc = self.surface.as_ref().map_or(destination, |s| s.dc);
        let colors = Colors::for_theme(settings.theme);
        fill(dc, client, colors.background);
        let Some(fonts) = self.fonts.as_ref() else {
            return;
        };
        if settings.compact {
            self.paint_compact(dc, dpi, fonts, colors, settings, snapshot, paused);
        } else {
            self.paint_full(
                dc,
                dpi,
                fonts,
                colors,
                settings,
                snapshot,
                history,
                paused,
                local_error,
            );
        }
        // A one-pixel boundary keeps the floating window distinguishable on any desktop.
        frame(dc, client, colors.border);
        if self.surface.is_some() {
            // SAFETY: both DCs remain valid throughout this synchronous paint.
            unsafe {
                BitBlt(destination, 0, 0, width, height, dc, 0, 0, SRCCOPY);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_compact(
        &self,
        dc: HDC,
        dpi: u32,
        fonts: &Fonts,
        colors: Colors,
        settings: &Settings,
        snapshot: &Snapshot,
        paused: bool,
    ) {
        let rates = if paused {
            (None, None)
        } else {
            (snapshot.download_bps, snapshot.upload_bps)
        };
        let cpu = if paused { None } else { snapshot.cpu_percent };
        let ram = if paused {
            None
        } else {
            snapshot.memory.map(|m| m.percent)
        };
        let lang = settings.language;
        let cells = [
            (
                12,
                108,
                format!("↓ {}", tr(lang, Key::Down)),
                format_rate(rates.0, settings.bits),
                colors.down,
            ),
            (
                110,
                206,
                format!("↑ {}", tr(lang, Key::Up)),
                format_rate(rates.1, settings.bits),
                colors.up,
            ),
            (212, 275, "CPU".to_owned(), format_percent(cpu), colors.text),
            (
                282,
                348,
                if paused { tr(lang, Key::Paused).to_owned() } else { "RAM".to_owned() },
                format_percent(ram),
                colors.text,
            ),
        ];
        for (left, right, label, value, color) in cells {
            text(
                dc,
                fonts.small,
                rect(left, 5, right, 21, dpi),
                &label,
                colors.muted,
                false,
            );
            text(
                dc,
                fonts.compact,
                rect(left, 23, right, 45, dpi),
                &value,
                color,
                false,
            );
        }
        let status_color = if paused || snapshot.error.is_some() {
            colors.warning
        } else {
            colors.down
        };
        fill(dc, rect(2, 2, 5, 52, dpi), status_color);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_full(
        &self,
        dc: HDC,
        dpi: u32,
        fonts: &Fonts,
        colors: Colors,
        settings: &Settings,
        snapshot: &Snapshot,
        history: &VecDeque<GraphPoint>,
        paused: bool,
        local_error: Option<&str>,
    ) {
        let lang = settings.language;
        text(
            dc,
            fonts.title,
            rect(14, 9, 270, 29, dpi),
            "Traffic Monitor Rust",
            colors.text,
            false,
        );
        let status = if paused {
            tr(lang, Key::Paused)
        } else if snapshot.error.is_some() {
            tr(lang, Key::Check)
        } else {
            tr(lang, Key::Live)
        };
        let status_color = if paused || snapshot.error.is_some() {
            colors.warning
        } else {
            colors.down
        };
        text(
            dc,
            fonts.small,
            rect(279, 11, 344, 29, dpi),
            status,
            status_color,
            true,
        );
        let adapter = snapshot
            .adapter
            .as_ref()
            .map_or(tr(lang, Key::SelectingAdapter), |a| a.name.as_str());
        text(
            dc,
            fonts.small,
            rect(14, 32, 344, 48, dpi),
            adapter,
            colors.muted,
            false,
        );

        fill(dc, rect(14, 55, 174, 109, dpi), colors.panel);
        fill(dc, rect(184, 55, 344, 109, dpi), colors.panel);
        text(
            dc,
            fonts.small,
            rect(24, 59, 164, 76, dpi),
            &format!("↓ {}", tr(lang, Key::Download)),
            colors.down,
            false,
        );
        text(
            dc,
            fonts.small,
            rect(194, 59, 334, 76, dpi),
            &format!("↑ {}", tr(lang, Key::Upload)),
            colors.up,
            false,
        );
        let down = if paused { None } else { snapshot.download_bps };
        let up = if paused { None } else { snapshot.upload_bps };
        text(
            dc,
            fonts.large,
            rect(24, 77, 168, 106, dpi),
            &format_rate(down, settings.bits),
            colors.text,
            false,
        );
        text(
            dc,
            fonts.large,
            rect(194, 77, 338, 106, dpi),
            &format_rate(up, settings.bits),
            colors.text,
            false,
        );

        let cpu = if paused { None } else { snapshot.cpu_percent };
        let memory = if paused {
            None
        } else {
            snapshot.memory.map(|m| m.percent)
        };
        text(
            dc,
            fonts.small,
            rect(14, 120, 80, 138, dpi),
            "CPU",
            colors.muted,
            false,
        );
        text(
            dc,
            fonts.normal,
            rect(92, 119, 174, 139, dpi),
            &format_percent(cpu),
            colors.text,
            true,
        );
        text(
            dc,
            fonts.small,
            rect(184, 120, 246, 138, dpi),
            "RAM",
            colors.muted,
            false,
        );
        text(
            dc,
            fonts.normal,
            rect(262, 119, 344, 139, dpi),
            &format_percent(memory),
            colors.text,
            true,
        );
        bar(
            dc,
            rect(14, 142, 174, 145, dpi),
            cpu,
            colors.border,
            colors.down,
        );
        bar(
            dc,
            rect(184, 142, 344, 145, dpi),
            memory,
            colors.border,
            colors.up,
        );
        let today = format!(
            "{}   ↓ {}    ↑ {}",
            tr(lang, Key::Today), format_bytes(snapshot.today_download),
            format_bytes(snapshot.today_upload)
        );
        text(
            dc,
            fonts.small,
            rect(14, 155, 344, 174, dpi),
            &today,
            colors.muted,
            false,
        );

        if settings.show_graph {
            graph(dc, rect(14, 184, 344, 222, dpi), history, colors);
        }
        let footer_y = if settings.show_graph { 231 } else { 183 };
        let warning = local_error.or(snapshot.error.as_deref());
        let footer = if let Some(error) = warning {
            error.to_owned()
        } else if paused {
            tr(lang, Key::FooterPaused).into()
        } else {
            format!("{} ms • {}", settings.interval_ms, tr(lang, Key::FooterOptions))
        };
        text(
            dc,
            fonts.small,
            rect(14, footer_y, 344, footer_y + 18, dpi),
            &footer,
            if warning.is_some() {
                colors.warning
            } else {
                colors.muted
            },
            false,
        );
    }
}

fn rect(left: i32, top: i32, right: i32, bottom: i32, dpi: u32) -> RECT {
    RECT {
        left: scale(left, dpi),
        top: scale(top, dpi),
        right: scale(right, dpi),
        bottom: scale(bottom, dpi),
    }
}

fn fill(dc: HDC, area: RECT, color: u32) {
    // SAFETY: use a process-owned stock brush, never delete it.
    unsafe {
        let brush = GetStockObject(DC_BRUSH);
        SetDCBrushColor(dc, color);
        FillRect(dc, &area, brush);
    }
}

fn frame(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = GetStockObject(DC_BRUSH);
        SetDCBrushColor(dc, color);
        FrameRect(dc, &area, brush);
    }
}

fn text(dc: HDC, font: HFONT, mut area: RECT, value: &str, color: u32, right: bool) {
    // Most frame text fits this stack buffer; truncation is followed by DrawText ellipsis.
    let mut wide = [0_u16; 512];
    let mut count = 0;
    for character in value.encode_utf16().take(wide.len() - 1) {
        wide[count] = character;
        count += 1;
    }
    unsafe {
        let selected = if font.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            font
        };
        let previous = SelectObject(dc, selected);
        SetTextColor(dc, color);
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            wide.as_ptr(),
            count as i32,
            &mut area,
            DT_SINGLELINE
                | DT_VCENTER
                | DT_END_ELLIPSIS
                | DT_NOPREFIX
                | if right { DT_RIGHT } else { DT_LEFT },
        );
        if !previous.is_null() && previous as isize != -1 {
            SelectObject(dc, previous);
        }
    }
}

fn bar(dc: HDC, area: RECT, percent: Option<f64>, background: u32, foreground: u32) {
    fill(dc, area, background);
    if let Some(percent) = percent.filter(|v| v.is_finite()) {
        let width =
            ((area.right - area.left) as f64 * percent.clamp(0.0, 100.0) / 100.0).round() as i32;
        if width > 0 {
            fill(
                dc,
                RECT {
                    right: area.left + width,
                    ..area
                },
                foreground,
            );
        }
    }
}

fn graph(dc: HDC, area: RECT, history: &VecDeque<GraphPoint>, colors: Colors) {
    fill(dc, area, colors.panel);
    let max = history
        .iter()
        .flat_map(|p| [p.down, p.up])
        .flatten()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .fold(1024.0_f64, f64::max);
    let height = (area.bottom - area.top - 4).max(1);
    let width = (area.right - area.left - 4).max(1);
    let count = history.len().max(2);
    unsafe {
        let previous = SelectObject(dc, GetStockObject(DC_PEN));
        SetDCPenColor(dc, colors.border);
        MoveToEx(dc, area.left, (area.top + area.bottom) / 2, null_mut());
        LineTo(dc, area.right, (area.top + area.bottom) / 2);
        for upload in [false, true] {
            SetDCPenColor(dc, if upload { colors.up } else { colors.down });
            let mut points = [POINT { x: 0, y: 0 }; crate::model::HISTORY_CAPACITY];
            let mut length = 0;
            for (index, sample) in history.iter().enumerate() {
                let value = if upload { sample.up } else { sample.down };
                if let Some(value) = value.filter(|v| v.is_finite() && *v >= 0.0) {
                    points[length] = POINT {
                        x: area.left
                            + 2
                            + (index as i64 * i64::from(width) / (count - 1) as i64) as i32,
                        y: area.bottom - 2 - (value.min(max) / max * height as f64).round() as i32,
                    };
                    length += 1;
                    if length == points.len() {
                        Polyline(dc, points.as_ptr(), length as i32);
                        length = 0;
                    }
                } else {
                    if length >= 2 {
                        Polyline(dc, points.as_ptr(), length as i32);
                    }
                    length = 0;
                }
            }
            if length >= 2 {
                Polyline(dc, points.as_ptr(), length as i32);
            }
        }
        if !previous.is_null() && previous as isize != -1 {
            SelectObject(dc, previous);
        }
    }
}
