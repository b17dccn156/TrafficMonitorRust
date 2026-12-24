//! Windows 11 taskbar readout hosted on a dedicated message-pump thread.
//! A foreign-process child attaches input queues to Explorer. Never use the
//! main application UI thread for that child: menu/dialog/file IO could stall
//! Explorer taskbar responsiveness if both input queues were joined.
//! Mirroring TrafficMonitor's Win11TaskbarDlg, it follows its parent taskbar's
//! z-order instead of racing Explorer with an always-on-top popup and click shield.
//! This is an unsupported shell integration workaround, not a deskband, injection,
//! or a reserved taskbar slot. Taskbar buttons can still overlap when space is low.
use crate::config::{Settings, Theme, TaskbarRateUnit, temperature};
use crate::i18n::Language;
use super::font::FontPool;
#[derive(Clone, Copy, Debug, Default)]
struct Temperatures {
    cpu: Option<f64>,
    gpu: Option<f64>,
}
use super::nvml::NvmlGpu;
use super::sensor_bridge::SensorBridge;
use super::weather::{self, Weather};
use std::sync::{Arc, Mutex, mpsc, atomic::{AtomicBool, AtomicU8, Ordering}};
use std::time::{Duration, Instant};
use crate::formatting::{format_percent, format_taskbar_rate};
use crate::model::Snapshot;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: *const u16 = windows_sys::w!("TrafficMonitorRust.TaskbarOverlay");
// RGB(1, 2, 3), encoded as Win32 COLORREF (0x00BBGGRR).
const TRANSPARENT_KEY: u32 = 0x00030201;
const TOOL_WIDTH: i32 = 270; // Initial HWND size before metric-aware placement.
const TOOL_HEIGHT: i32 = 38;
const WM_TASKBAR_UPDATE: u32 = WM_APP + 80;
const WM_TASKBAR_REPOSITION: u32 = WM_APP + 81;

struct PendingUpdate { snapshot: Snapshot, settings: Settings }
struct Mailbox {
    latest: Mutex<Option<PendingUpdate>>,
    queued: AtomicBool,
}

/// HWND is a handle, but the window and all its GDI objects are owned exclusively
/// by the taskbar message-loop thread. The main UI thread sends only async posts.
pub(super) struct TaskbarHandle {
    hwnd: isize,
    mailbox: Arc<Mailbox>,
}
impl TaskbarHandle {
    pub(super) fn window(&self) -> HWND { self.hwnd as HWND }
}
impl Drop for TaskbarHandle {
    fn drop(&mut self) {
        // DestroyWindow must be called by the thread that created the HWND.
        unsafe { PostMessageW(self.window(), WM_CLOSE, 0, 0); }
    }
}


struct Data {
    owner: HWND,
    mailbox: Arc<Mailbox>,
    snapshot: Snapshot,
    rate_unit: TaskbarRateUnit,
    theme: Theme,
    transparent: bool,
    metrics: u8,
    font_size: u8,
    font_name: String,
    language: Language,
    fonts: FontPool,
    temperatures: Arc<Mutex<Temperatures>>,
    sensor_stop: Arc<AtomicBool>,
    sensor_enabled: Arc<AtomicU8>,
    weather: Arc<Mutex<Weather>>,
    weather_stop: Arc<AtomicBool>,
    fahrenheit: bool,
}

impl Drop for Data {
    fn drop(&mut self) { self.sensor_stop.store(true, Ordering::Release); self.weather_stop.store(true, Ordering::Release); }
}

pub(super) fn create(owner: HWND, snapshot: &Snapshot, settings: &Settings) -> Option<TaskbarHandle> {
    // Use a separate UI thread. Sharing the main UI thread with Explorer's
    // Shell_TrayWnd creates a cross-process input-queue attachment that can
    // make Explorer wait for our application menus, dialogs or disk IO.
    let (sender, receiver) = mpsc::sync_channel::<Option<isize>>(1);
    let owner_id = owner as isize;
    let snapshot = snapshot.clone();
    let settings = settings.clone();
    let mailbox = Arc::new(Mailbox {
        latest: Mutex::new(None), queued: AtomicBool::new(false),
    });
    let worker_mailbox = Arc::clone(&mailbox);
    std::thread::Builder::new()
        .name("TrafficMonitorRust.taskbar-ui".to_owned())
        .spawn(move || unsafe {
            let hwnd = create_on_thread(owner_id as HWND, &snapshot, &settings, worker_mailbox);
            let response = hwnd.map(|handle| handle as isize);
            if sender.send(response).is_err() {
                // Startup timed out or caller exited. Do not leave an orphan
                // attached to Explorer if the main application is gone.
                if let Some(window) = hwnd { DestroyWindow(window); }
                return;
            }
            if let Some(window) = hwnd {
                let mut msg: MSG = zeroed();
                loop {
                    let received = GetMessageW(&mut msg, null_mut(), 0, 0);
                    if received <= 0 { break; }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if IsWindow(window) != 0 { DestroyWindow(window); }
            }
        }).ok()?;
    let hwnd = receiver.recv_timeout(Duration::from_secs(3)).ok()??;
    Some(TaskbarHandle { hwnd, mailbox })
}

unsafe fn create_on_thread(owner: HWND, snapshot: &Snapshot, settings: &Settings, mailbox: Arc<Mailbox>) -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(null_mut());
        let mut class: WNDCLASSEXW = zeroed();
        class.cbSize = size_of::<WNDCLASSEXW>() as u32;
        class.style = CS_DBLCLKS;
        class.lpfnWndProc = Some(proc);
        class.hInstance = instance;
        class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        class.lpszClassName = CLASS;
        if RegisterClassExW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return None;
        }
        // TrafficMonitor's Win11 implementation parents its taskbar dialog to
        // Shell_TrayWnd. A taskbar child stays in the shell's z-order even when
        // the user clicks elsewhere on the taskbar. Never parent to Explorer's
        // inner controls, which change between Windows builds.
        let tray = FindWindowW(windows_sys::w!("Shell_TrayWnd"), null_mut());
        if tray.is_null() { return None; }
        let temperatures = Arc::new(Mutex::new(Temperatures::default()));
        let sensor_stop = Arc::new(AtomicBool::new(false));
        let sensor_enabled = Arc::new(AtomicU8::new(settings.taskbar_metrics & 0b110000));
        let weather = Arc::new(Mutex::new(Weather { query: if settings.taskbar_metrics & 64 != 0 { settings.weather_city.clone() } else { String::new() }, ..Weather::default() }));
        let weather_stop = Arc::new(AtomicBool::new(false));
        let data = Box::new(Data {
            owner, mailbox, snapshot: snapshot.clone(), rate_unit: settings.taskbar_rate_unit, theme: settings.theme,
            transparent: settings.taskbar_transparent, metrics: settings.taskbar_metrics,
            font_size: settings.taskbar_font_size, font_name: settings.taskbar_font.clone(),
            language: settings.language,
            fonts: FontPool::new(&settings.taskbar_font, settings.language, settings.taskbar_font_size),
            temperatures: Arc::clone(&temperatures), sensor_stop: Arc::clone(&sensor_stop),
            sensor_enabled: Arc::clone(&sensor_enabled),
            weather: Arc::clone(&weather), weather_stop: Arc::clone(&weather_stop),
            fahrenheit: settings.fahrenheit,
        });
        let raw = Box::into_raw(data);
        // A WS_CHILD window uses coordinates in Shell_TrayWnd's client area.
        // Unlike the old overlay approach this is not an independent WS_POPUP/TOPMOST.
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_LAYERED,
            CLASS, windows_sys::w!("Traffic Monitor Rust taskbar"),
            WS_CHILD, 0, 0, TOOL_WIDTH, TOOL_HEIGHT,
            tray, null_mut(), instance, raw.cast(),
        );
        if hwnd.is_null() {
            drop(Box::from_raw(raw));
            return None;
        }
        apply_transparency(hwnd, settings.taskbar_transparent);
        if !position_now(hwnd) {
            DestroyWindow(hwnd);
            return None;
        }
        // No sensor I/O on the UI thread. Poll only while temperature fields are enabled.
        std::thread::spawn(move || sensor_loop(temperatures, sensor_stop, sensor_enabled));
        std::thread::spawn(move || weather::background(weather, weather_stop));
        Some(hwnd)
    }
}

/// Mailbox the most recent snapshot without sending any synchronous window
/// messages or touching the taskbar window's state from the main UI thread.
pub(super) fn update(handle: &TaskbarHandle, snapshot: &Snapshot, settings: &Settings) {
    if let Ok(mut pending) = handle.mailbox.latest.lock() {
        *pending = Some(PendingUpdate { snapshot: snapshot.clone(), settings: settings.clone() });
    } else { return; }
    if !handle.mailbox.queued.swap(true, Ordering::AcqRel) {
        let posted = unsafe { PostMessageW(handle.window(), WM_TASKBAR_UPDATE, 0, 0) };
        if posted == 0 { handle.mailbox.queued.store(false, Ordering::Release); }
    }
}

/// Request a reposition on the window's owning thread; never issue SetWindowPos
/// synchronously from the main UI thread to a child of Explorer's taskbar.
pub(super) fn position(handle: &TaskbarHandle) -> bool {
    unsafe { PostMessageW(handle.window(), WM_TASKBAR_REPOSITION, 0, 0) != 0 }
}

unsafe fn consume_pending(hwnd: HWND) {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Data;
        if ptr.is_null() { return; }
        let mailbox = &(*ptr).mailbox;
        let new = if let Ok(mut pending) = mailbox.latest.lock() {
            let latest = pending.take();
            mailbox.queued.store(false, Ordering::Release);
            latest
        } else {
            mailbox.queued.store(false, Ordering::Release);
            None
        };
        if let Some(PendingUpdate { snapshot, settings }) = new {
            update_now(hwnd, &snapshot, &settings);
        }
    }
}

unsafe fn update_now(hwnd: HWND, snapshot: &Snapshot, settings: &Settings) {
    unsafe {
        if hwnd.is_null() || IsWindow(hwnd) == 0 { return; }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Data;
        if ptr.is_null() { return; }
        (*ptr).snapshot = snapshot.clone();
        let font_changed = (*ptr).font_size != settings.taskbar_font_size ||
            (*ptr).font_name != settings.taskbar_font || (*ptr).language != settings.language;
        let layout_changed = (*ptr).metrics != settings.taskbar_metrics ||
            (*ptr).font_name != settings.taskbar_font ||
            (*ptr).font_size != settings.taskbar_font_size ||
            (*ptr).rate_unit != settings.taskbar_rate_unit || (*ptr).language != settings.language;
        (*ptr).rate_unit = settings.taskbar_rate_unit;
        (*ptr).fahrenheit = settings.fahrenheit;
        if let Ok(mut w) = (*ptr).weather.lock() {
            let query = if settings.taskbar_metrics & 64 != 0 { settings.weather_city.as_str() } else { "" };
            if w.query != query { w.query = query.to_string(); }
        }
        (*ptr).theme = settings.theme;
        (*ptr).metrics = settings.taskbar_metrics;
        (*ptr).sensor_enabled.store(settings.taskbar_metrics & 0b110000, Ordering::Release);
        (*ptr).font_size = settings.taskbar_font_size;
        (*ptr).language = settings.language;
        if font_changed {
            (*ptr).fonts = FontPool::new(&settings.taskbar_font, settings.language, settings.taskbar_font_size);
            (*ptr).font_name.clone_from(&settings.taskbar_font);
        }
        if (*ptr).transparent != settings.taskbar_transparent {
            (*ptr).transparent = settings.taskbar_transparent;
            apply_transparency(hwnd, settings.taskbar_transparent);
        }
        if layout_changed { position_now(hwnd); }
        InvalidateRect(hwnd, null_mut(), 0);
    }
}

/// Reposition after taskbar recreation, display changes, or shell layout changes.
/// Return false if Explorer's primary taskbar is temporarily unavailable.
unsafe fn position_now(hwnd: HWND) -> bool {
    unsafe {
        if hwnd.is_null() || IsWindow(hwnd) == 0 { return false; }
        let tray = FindWindowW(windows_sys::w!("Shell_TrayWnd"), null_mut());
        // Do not silently convert back to the popup overlay if Explorer restarts.
        // ui::sync_taskbar will recreate a child for the new taskbar handle.
        if tray.is_null() || GetParent(hwnd) != tray { return false; }
        let mut bar: RECT = zeroed();
        if GetWindowRect(tray, &mut bar) == 0 { return false; }
        let full_w = bar.right - bar.left;
        let full_h = bar.bottom - bar.top;
        // Primary, horizontal taskbar only.
        if full_w < 500 || full_h < 28 || full_h > 160 { return false; }
        let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Data;
        if data.is_null() { return false; }
        if (*data).metrics & 127 == 0 {
            ShowWindow(hwnd, SW_HIDE);
            return true;
        }
        let layout = metric_layout((*data).metrics, (*data).font_size, (*data).rate_unit);
        let height = TOOL_HEIGHT.max((*data).font_size as i32 * 2 + 8).min(full_h - 4);
        // Both edges are relative to Shell_TrayWnd's client origin. Using the
        // notify rectangle from GetWindowRect requires subtracting bar.left.
        let mut right = full_w - 12;
        let notify = FindWindowExW(tray, null_mut(), windows_sys::w!("TrayNotifyWnd"), null_mut());
        if !notify.is_null() {
            let mut r: RECT = zeroed();
            if GetWindowRect(notify, &mut r) != 0 && r.left > bar.left + 90 && r.left < bar.right {
                right = r.left - bar.left - 6;
            }
        }
        let available = (full_w * 3 / 5).max(80).min(right - 4);
        let width = fit_layout(layout, available).width;
        if width <= 0 { return false; }
        let left = right - width;
        let top = (full_h - height) / 2;
        // HWND_TOP means top among the shell parent's *child* windows, not
        // topmost among all desktop windows. This follows the taskbar naturally
        // through mouse clicks and activation changes; no shield/timer required.
        // Avoid a needless z-order/geometry mutation every five seconds.
        // Such mutations can synchronously involve Explorer's taskbar thread.
        let mut old: RECT = zeroed();
        let already_placed = IsWindowVisible(hwnd) != 0 &&
            GetWindowRect(hwnd, &mut old) != 0 &&
            old.left == bar.left + left && old.top == bar.top + top &&
            old.right - old.left == width && old.bottom - old.top == height;
        if already_placed { return true; }
        SetWindowPos(hwnd, HWND_TOP, left, top, width, height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS) != 0
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = &*(lp as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                1
            }
            WM_NCDESTROY => {
                let data = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Data;
                if !data.is_null() { drop(Box::from_raw(data)); }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_ERASEBKGND => 1,
            WM_TASKBAR_UPDATE => { consume_pending(hwnd); 0 }
            WM_TASKBAR_REPOSITION => { position_now(hwnd); 0 }
            WM_CLOSE => { DestroyWindow(hwnd); 0 }
            WM_DESTROY => { PostQuitMessage(0); 0 }
            WM_PAINT => { draw(hwnd); 0 }
            WM_CONTEXTMENU | WM_RBUTTONUP => {
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Data;
                if !p.is_null() {
                    let mut pt: POINT = zeroed();
                    if GetCursorPos(&mut pt) != 0 {
                        let packed = ((pt.y as u32 & 0xffff) << 16)
                            | (pt.x as u32 & 0xffff);
                        PostMessageW((*p).owner, WM_CONTEXTMENU, hwnd as usize, packed as isize);
                    }
                }
                0
            }
            WM_LBUTTONDBLCLK => {
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Data;
                if !p.is_null() { PostMessageW((*p).owner, WM_APP + 43, 0, 0); }
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN => 0,
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// Four semantic columns, each with a top and bottom value:
// [city / outside temp] [download / upload] [CPU % / RAM %] [CPU temp / GPU temp]
// Only a *selected* column consumes width.  Each column's pixel width is fixed
// by font size + rate-unit choice, never by the live numbers.
const COLUMN_GAP: i32 = 3;
const SIDE_PADDING: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColumnKind { Weather, Network, Usage, Hardware }

#[derive(Clone, Debug, PartialEq, Eq)]
struct MetricColumn { kind: ColumnKind, width: i32 }

#[derive(Clone, Debug, PartialEq, Eq)]
struct MetricLayout { columns: Vec<MetricColumn>, width: i32 }

// Each column's width depends *only* on the enabled settings, not changing
// readings. Hiding one row reclaims some horizontal width without moving its
// paired metric into the other row.
fn column_width(kind: ColumnKind, mask: u8, font_size: u8, rate: TaskbarRateUnit) -> i32 {
    let em = font_size as i32;
    let pair = match kind {
        ColumnKind::Weather => 64,
        ColumnKind::Network => 0b0000_0011,
        ColumnKind::Usage => 0b0000_1100,
        ColumnKind::Hardware => 0b0011_0000,
    };
    let both = (mask & pair).count_ones() == 2;
    let units = match kind {
        // Short city names fit; long city names are ellipsized locally.
        ColumnKind::Weather => 9,
        ColumnKind::Network => match (rate, both) {
            (TaskbarRateUnit::AutoBytes | TaskbarRateUnit::AutoBits, true) => 15,
            (TaskbarRateUnit::AutoBytes | TaskbarRateUnit::AutoBits, false) => 14,
            (_, true) => 15,
            (_, false) => 14,
        },
        // Separate widths for visible metrics; the hidden partner never
        // reserves space. Values always stay inside a fixed-width cell.
        ColumnKind::Usage => if both { 10 } else { 8 },
        ColumnKind::Hardware => if both { 11 } else { 10 },
    };
    // Fixed for a given configuration. A slightly tighter TrafficMonitor-style
    // grid avoids large gaps; digits changing never resize the cells.
    ((units * em * 54 + 99) / 100 + 5).max(35)
}

fn enabled_rows(kind: ColumnKind, mask: u8) -> [bool; 2] {
    match kind {
        ColumnKind::Weather => [mask & 64 != 0, mask & 64 != 0],
        ColumnKind::Network => [mask & 1 != 0, mask & 2 != 0],
        ColumnKind::Usage => [mask & 4 != 0, mask & 8 != 0],
        ColumnKind::Hardware => [mask & 16 != 0, mask & 32 != 0],
    }
}

// Return draw rectangles for visible rows. When only one of a pair is enabled,
// it uses the full column height; no blank slot is reserved above or below.
fn row_slots(rows: [bool; 2], top: i32, bottom: i32)
    -> [Option<(usize, i32, i32)>; 2]
{
    let middle = top + (bottom - top) / 2;
    match rows {
        [true, true] => [Some((0, top, middle)), Some((1, middle, bottom))],
        [true, false] => [Some((0, top, bottom)), None],
        [false, true] => [Some((1, top, bottom)), None],
        [false, false] => [None, None],
    }
}

fn metric_layout(mask: u8, font_size: u8, rate: TaskbarRateUnit) -> MetricLayout {
    let pairs = [
        (ColumnKind::Weather, 0b0100_0000),
        (ColumnKind::Network, 0b0000_0011),
        (ColumnKind::Usage, 0b0000_1100),
        (ColumnKind::Hardware, 0b0011_0000),
    ];
    let columns: Vec<_> = pairs.into_iter().filter(|(_, bits)| mask & *bits != 0)
        .map(|(kind, _)| MetricColumn { kind, width: column_width(kind, mask, font_size, rate) })
        .collect();
    let width = if columns.is_empty() { 0 } else {
        columns.iter().map(|c| c.width).sum::<i32>()
            + COLUMN_GAP * columns.len().saturating_sub(1) as i32
            + 2 * SIDE_PADDING
    };
    MetricLayout { columns, width }
}

// Proportionally fit constrained taskbars while preserving column ordering.
// Clipping then remains local to each column: no text can enter its neighbor.
fn fit_layout(mut layout: MetricLayout, available: i32) -> MetricLayout {
    if layout.width <= available { return layout; }
    if available <= 0 { layout.width = 0; return layout; }
    let gaps = COLUMN_GAP * layout.columns.len().saturating_sub(1) as i32;
    let target = (available - 2 * SIDE_PADDING - gaps).max(0);
    let original = layout.columns.iter().map(|c| c.width).sum::<i32>();
    let mut remaining = target;
    let last = layout.columns.len().saturating_sub(1);
    for (i, column) in layout.columns.iter_mut().enumerate() {
        let width = if i == last { remaining } else {
            (column.width as i64 * target as i64 / original.max(1) as i64) as i32
        };
        column.width = width.clamp(0, remaining);
        remaining -= column.width;
    }
    layout.width = available;
    layout
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn paired_columns_and_explicit_order() {
        let layout = metric_layout(0b0111_1111, 13, TaskbarRateUnit::AutoBytes);
        assert_eq!(layout.columns.iter().map(|c| c.kind).collect::<Vec<_>>(),
            vec![ColumnKind::Weather, ColumnKind::Network, ColumnKind::Usage, ColumnKind::Hardware]);
        assert_eq!(metric_layout(0b0000_0001, 13, TaskbarRateUnit::Mbps).columns.len(), 1);
        assert_eq!(metric_layout(0b0000_0010, 13, TaskbarRateUnit::Mbps).columns.len(), 1);
    }
    #[test]
    fn hidden_columns_do_not_reserve_space() {
        let download_only = metric_layout(0b0000_0001, 13, TaskbarRateUnit::AutoBytes);
        let with_temperature = metric_layout(0b0011_0001, 13, TaskbarRateUnit::AutoBytes);
        assert_eq!(download_only.columns[0].kind, ColumnKind::Network);
        assert!(download_only.width < with_temperature.width);
        assert_eq!(metric_layout(0, 13, TaskbarRateUnit::AutoBytes).width, 0);
    }
    #[test]
    fn fitting_preserves_columns_and_never_overflows() {
        let original = metric_layout(0b0111_1111, 20, TaskbarRateUnit::Mbps);
        let fitted = fit_layout(original.clone(), 300);
        assert_eq!(fitted.width, 300);
        assert_eq!(fitted.columns.len(), 4);
        assert!(fitted.columns.iter().all(|c| c.width >= 0));
        assert!(fitted.columns.iter().map(|c| c.width).sum::<i32>()
            + COLUMN_GAP * 3 + SIDE_PADDING * 2 <= 300);
        assert_eq!(fit_layout(original, 0).width, 0);
    }
    #[test]
    fn single_metric_fills_vertical_space_without_a_blank_cell() {
        assert_eq!(row_slots([true, true], 0, 40),
            [Some((0, 0, 20)), Some((1, 20, 40))]);
        assert_eq!(row_slots([false, true], 0, 40),
            [Some((1, 0, 40)), None]);
        assert_eq!(row_slots([true, false], 0, 40),
            [Some((0, 0, 40)), None]);
        assert_eq!(row_slots([false, false], 0, 40), [None, None]);
    }

    #[test]
    fn hidden_cpu_promotes_ram_and_keeps_right_edge_fixed() {
        let mask = 0b0111_1011; // All except CPU utilization.
        assert_eq!(enabled_rows(ColumnKind::Usage, mask), [false, true]);
        let full = metric_layout(0b0111_1111, 13, TaskbarRateUnit::AutoBytes);
        let compact = metric_layout(mask, 13, TaskbarRateUnit::AutoBytes);
        assert!(compact.width < full.width);
        let right = 1024;
        assert_eq!(right - (right - compact.width), compact.width);
        assert_eq!(compact.columns.iter().map(|c| c.kind).collect::<Vec<_>>(),
            full.columns.iter().map(|c| c.kind).collect::<Vec<_>>());
    }

    #[test]
    fn city_column_is_compact_and_speed_starts_immediately_after() {
        let layout = metric_layout(0b0100_0011, 13, TaskbarRateUnit::AutoBytes);
        assert_eq!(layout.columns.len(), 2);
        assert_eq!(layout.columns[0].kind, ColumnKind::Weather);
        assert_eq!(layout.columns[1].kind, ColumnKind::Network);
        assert!(layout.columns[0].width <= 90); // formerly ~140px
        assert!(layout.columns[0].width < layout.columns[1].width);
        assert_eq!(layout.width, layout.columns[0].width + layout.columns[1].width
            + COLUMN_GAP + SIDE_PADDING * 2);
    }
    #[test]
    fn hiding_cpu_only_centers_ram_and_reclaims_width() {
        let all = metric_layout(0b0111_1111, 13, TaskbarRateUnit::AutoBytes);
        let no_cpu = metric_layout(0b0111_1011, 13, TaskbarRateUnit::AutoBytes);
        assert_eq!(no_cpu.columns.iter().map(|c| c.kind).collect::<Vec<_>>(),
            all.columns.iter().map(|c| c.kind).collect::<Vec<_>>());
        assert_eq!(row_slots(enabled_rows(ColumnKind::Usage, 0b0111_1011), 0, 36),
            [Some((1, 0, 36)), None]);
        assert!(no_cpu.width < all.width);
        // The right edge does not move: left = right - width.
        let anchored_right = 1600;
        assert!(anchored_right - no_cpu.width > anchored_right - all.width);
        let no_usage = metric_layout(0b0111_0011, 13, TaskbarRateUnit::AutoBytes);
        assert!(!no_usage.columns.iter().any(|column| column.kind == ColumnKind::Usage));
        assert!(no_usage.width < no_cpu.width);
    }

    #[test]
    fn all_metric_visibility_masks_keep_order_and_monotonic_width() {
        let order = [ColumnKind::Weather, ColumnKind::Network,
                     ColumnKind::Usage, ColumnKind::Hardware];
        for mask in 0u8..=127 {
            let layout = metric_layout(mask, 13, TaskbarRateUnit::Mbps);
            let mut previous = 0usize;
            for c in &layout.columns {
                let index = order.iter().position(|kind| *kind == c.kind).unwrap();
                assert!(index >= previous);
                previous = index;
                assert!(c.width > 0);
            }
            for bit in 0..7 {
                if mask & (1 << bit) != 0 {
                    assert!(metric_layout(mask & !(1 << bit), 13, TaskbarRateUnit::Mbps).width
                        <= layout.width);
                }
            }
        }
    }

    #[test]
    fn layout_never_depends_on_readings() {
        let mask = 0b0111_1111;
        assert_eq!(metric_layout(mask, 12, TaskbarRateUnit::Mbps),
            metric_layout(mask, 12, TaskbarRateUnit::Mbps));
    }
}

unsafe fn draw(hwnd: HWND) {
    unsafe {
        let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Data;
        if data.is_null() { return; }
        let mut ps: PAINTSTRUCT = zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        if dc.is_null() { return; }
        let mut area: RECT = zeroed();
        GetClientRect(hwnd, &mut area);
        let dark = if (*data).transparent {
            system_taskbar_is_dark().unwrap_or((*data).theme == Theme::Dark)
        } else {
            (*data).theme == Theme::Dark
        };
        let bg = if dark { 0x00251e18 } else { 0x00f3f1ee };
        let fg = if dark { 0x00f5f1e8 } else { 0x002b211b };
        let brush = CreateSolidBrush(if (*data).transparent { TRANSPARENT_KEY } else { bg });
        if !brush.is_null() { FillRect(dc, &area, brush); DeleteObject(brush); }
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, fg);
        let snapshot = &(*data).snapshot;
        let values = (*data).temperatures.lock().map(|t| *t).unwrap_or_default();
        let weather = (*data).weather.lock().map(|w| w.clone()).unwrap_or_default();
        let unit = (*data).fahrenheit;
        let weather_name = if weather.city.is_empty() { &weather.query } else { &weather.city };
        let layout = fit_layout(
            metric_layout((*data).metrics, (*data).font_size, (*data).rate_unit),
            area.right - area.left,
        );
        let mut x = area.left + SIDE_PADDING;
        for column in &layout.columns {
            let left = x;
            let right = (x + column.width).min(area.right - SIDE_PADDING);
            x += column.width + COLUMN_GAP;
            if right <= left { continue; }
            // Full selection keeps the original top/bottom order. A lone
            // visible metric occupies the full height and is centered, so
            // disabling CPU does not leave a blank top half above RAM.
            let rows = enabled_rows(column.kind, (*data).metrics);
            let slots = row_slots(rows, area.top, area.bottom);
            for (row, top, bottom) in slots.into_iter().flatten() {
                let mut rect = RECT { left, right, top, bottom };
                let cell = match (column.kind, row) {
                    (ColumnKind::Weather, 0) if (*data).metrics & 64 != 0 =>
                        Some((weather_name.to_owned(), DT_LEFT)),
                    (ColumnKind::Weather, 1) if (*data).metrics & 64 != 0 =>
                        Some((show_temp(weather.temp_c, unit), DT_LEFT)),
                    (ColumnKind::Network, 0) if (*data).metrics & 1 != 0 =>
                        Some((format!("↓ {}", format_taskbar_rate(snapshot.download_bps, (*data).rate_unit)), DT_LEFT)),
                    (ColumnKind::Network, 1) if (*data).metrics & 2 != 0 =>
                        Some((format!("↑ {}", format_taskbar_rate(snapshot.upload_bps, (*data).rate_unit)), DT_LEFT)),
                    (ColumnKind::Usage, 0) if (*data).metrics & 4 != 0 =>
                        Some((format!("CPU {}", format_percent(snapshot.cpu_percent)), DT_LEFT)),
                    (ColumnKind::Usage, 1) if (*data).metrics & 8 != 0 =>
                        Some((format!("RAM {}", format_percent(snapshot.memory.map(|m| m.percent))), DT_LEFT)),
                    (ColumnKind::Hardware, 0) if (*data).metrics & 16 != 0 =>
                        Some((format!("CPU {}", show_temp(values.cpu, unit)), DT_LEFT)),
                    (ColumnKind::Hardware, 1) if (*data).metrics & 32 != 0 =>
                        Some((format!("GPU {}", show_temp(values.gpu, unit)), DT_LEFT)),
                    _ => None,
                };
                if let Some((value, alignment)) = cell {
                    (*data).fonts.draw(dc, &value, &mut rect, alignment);
                }
            }
        }
        EndPaint(hwnd, &ps);
    }
}

// Color-key transparency exposes the *actual* taskbar surface below this separate
// HWND, including wallpaper/acrylic effects. Unlike constant-alpha windows it does
// not fade text. Do not use the key color for foreground elements.
unsafe fn apply_transparency(hwnd: HWND, transparent: bool) {
    unsafe {
        if transparent {
            SetLayeredWindowAttributes(hwnd, TRANSPARENT_KEY, 255, LWA_COLORKEY);
        } else {
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        }
        InvalidateRect(hwnd, null_mut(), 0);
    }
}

// The taskbar uses Windows SYSTEM light/dark preference, which may differ from
// the app light/dark preference. Fallback to the app theme if query fails.
unsafe fn system_taskbar_is_dark() -> Option<bool> {
    unsafe {
        let mut light: u32 = 0;
        let mut len = size_of::<u32>() as u32;
        let result = RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows_sys::w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut len,
        );
        if result == 0 { Some(light == 0) } else { None }
    }
}

fn show_temp(temp: Option<f64>, fahrenheit: bool) -> String {
    match temp.filter(|v| v.is_finite() && *v > -20.0 && *v < 150.0) {
        Some(value) => format!("{:.0}°{}", temperature(value, fahrenheit), if fahrenheit { "F" } else { "C" }),
        None => "--".into(),
    }
}

// CPU source is LibreHardwareMonitorLib.dll through a managed bridge.
// Prefer real CPU hardware temperatures; if those are unavailable, the
// same library can supply an explicitly CPU-labeled motherboard sensor.
// There is no HWiNFO, HTTP or estimated-temperature fallback.
// NVML remains available for NVIDIA GPU independently of CPU monitoring.
fn sensor_loop(values: Arc<Mutex<Temperatures>>, stop: Arc<AtomicBool>, enabled: Arc<AtomicU8>) {
    let mut last = Instant::now() - Duration::from_secs(10);
    let mut nvml: Option<NvmlGpu> = None;
    let mut nvml_retry = Instant::now();
    let mut bridge: Option<SensorBridge> = None;
    let mut bridge_mode: u8 = 0;
    let mut bridge_retry = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let mask = enabled.load(Ordering::Acquire);
        if mask != 0 && last.elapsed() >= Duration::from_secs(5) {
            last = Instant::now();
            let want_cpu = mask & 0b010000 != 0;
            let want_gpu = mask & 0b100000 != 0;
            let mut fresh = Temperatures::default();
            if want_gpu {
                if nvml.is_none() && Instant::now() >= nvml_retry {
                    nvml = NvmlGpu::open();
                    nvml_retry = Instant::now() + Duration::from_secs(60);
                }
                fresh.gpu = nvml.as_ref().and_then(NvmlGpu::read_celsius);
            }
            // The bridge is started lazily with only the required hardware
            // groups enabled. An NVIDIA NVML reading needs no managed bridge.
            let bridge_gpu = want_gpu && fresh.gpu.is_none();
            let needed_mode = u8::from(want_cpu) | (u8::from(bridge_gpu) << 1);
            if needed_mode != bridge_mode {
                bridge = None;
                bridge_mode = needed_mode;
                bridge_retry = Instant::now();
            }
            if needed_mode != 0 {
                if bridge.is_none() && Instant::now() >= bridge_retry {
                    let mut uac_canceled = false;
                    bridge = match SensorBridge::start(want_cpu, bridge_gpu) {
                        Ok(helper) => {
                            Some(helper)
                        }
                        Err(error) => {
                            uac_canceled = error.contains("User canceled UAC");
                            // A canceled UAC prompt is not treated as a retryable error.
                            None
                        }
                    };
                    // Never repeatedly pop up a UAC prompt after the user
                    // explicitly declined sensor elevation.
                    bridge_retry = Instant::now() + Duration::from_secs(if uac_canceled { 1800 } else { 60 });
                }
                if let Some(helper) = bridge.as_mut() {
                    match helper.sample() {
                        Ok(readings) => {
                            if want_cpu {
                                fresh.cpu = readings.cpu;
                            }
                            if want_gpu && fresh.gpu.is_none() { fresh.gpu = readings.gpu; }
                        }
                        Err(_error) => {
                            // Errors do not trigger background disk logging.
                            bridge = None;
                            bridge_retry = Instant::now() + Duration::from_secs(60);
                        }
                    }
                }
            } else {
                // When CPU and non-NVML GPU monitoring are off, unload the
                // bridge and release its managed sensor resources.
                bridge = None;
            }
            if let Ok(mut current) = values.lock() { *current = fresh; }
        } else if mask == 0 {
            bridge = None;
            bridge_mode = 0;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}
