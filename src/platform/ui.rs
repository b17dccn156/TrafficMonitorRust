//! Native window/tray integration. All application state belongs to the UI thread.
//!
//! GWLP_USERDATA holds a RefCell whose Box is owned by run(), not by the window.
//! Reentrant callbacks use try_borrow; popup menus and modal dialogs run only after
//! state borrows have ended. The sampler communicates by a latest-only mailbox.
use super::draw::{logical_size, scale, GraphPoint, Renderer};
use super::worker::{Worker, WM_HISTORY_READY, WM_METRICS_READY};
use crate::config::{Settings, Theme, TaskbarRateUnit};
use crate::formatting::{format_percent, format_rate};
use crate::model::{AdapterSelection, Snapshot, HISTORY_CAPACITY};
use crate::i18n::{tr, Language, Key};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 42;
const WM_SHOW_REQUEST: u32 = WM_APP + 43;
const TIMER_TASKBAR: usize = 0x713;
const ID_SHOW: u32 = 10;
const ID_COMPACT: u32 = 11;
const ID_TOPMOST: u32 = 12;
const ID_GRAPH: u32 = 13;
const ID_BITS: u32 = 14;
const ID_THEME: u32 = 15;
const ID_DOCK: u32 = 16;
const ID_TASKBAR: u32 = 23;
const ID_TASKBAR_TRANSPARENT: u32 = 24;
const ID_CITY: u32 = 63;
const ID_RATE_UNIT_BASE: u32 = 70;
const ID_CELSIUS: u32 = 64;
const ID_FAHRENHEIT: u32 = 65;
const ID_TEMPERATURE_HELP: u32 = 66;
const WM_CITY_SELECTED: u32 = WM_APP + 47;
const ID_METRIC_BASE: u32 = 30;
const ID_FONT_BASE: u32 = 40;
const ID_FONT_SIZE_BASE: u32 = 150;
const ID_FONT_AUTO: u32 = 90;
const ID_FONT_PICK: u32 = 91;
const ID_LANGUAGE_BASE: u32 = 300;
const FONT_PRESETS: [&str; 12] = [
    "Segoe UI", "Microsoft YaHei UI", "Microsoft JhengHei UI", "Yu Gothic UI",
    "Malgun Gothic", "Noto Sans CJK SC", "Noto Sans CJK TC", "Noto Sans CJK JP",
    "Noto Sans CJK KR", "Arial", "Tahoma", "Consolas",
];
const ID_PAUSE: u32 = 17;
const ID_STARTUP: u32 = 18;
const ID_FOLDER: u32 = 19;
const ID_HISTORY: u32 = 20;
const ID_DETAILS: u32 = 21;
const ID_QUIT: u32 = 22;
const ID_AUTO: u32 = 100;
const ID_INTERVAL: u32 = 200;
const ID_ADAPTER: u32 = 1000;

struct App {
    settings: Settings,
    worker: Option<Worker>,
    snapshot: Snapshot,
    graph: VecDeque<GraphPoint>,
    renderer: Renderer,
    paused: bool,
    dpi: u32,
    icon: HICON,
    tray_added: bool,
    taskbar_window: Option<super::taskbar::TaskbarHandle>,
    taskbar_created: u32,
    last_tooltip: String,
    last_tooltip_at: Instant,
    local_error: Option<String>,
}

impl App {
    fn new(settings: Settings, icon: HICON) -> Self {
        Self {
            settings,
            worker: None,
            snapshot: Snapshot::default(),
            graph: VecDeque::with_capacity(HISTORY_CAPACITY),
            renderer: Renderer::default(),
            paused: false,
            dpi: 96,
            icon,
            tray_added: false,
            taskbar_window: None,
            taskbar_created: 0,
            last_tooltip: String::new(),
            last_tooltip_at: Instant::now() - Duration::from_secs(2),
            local_error: None,
        }
    }
}

struct MutexHandle(HANDLE);
impl Drop for MutexHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct Icon {
    handle: HICON,
    owned: bool,
}

impl Icon {
    fn new(instance: HINSTANCE) -> Self {
        let mut mask = [0xff_u8; 128];
        let mut pixels = [0_u8; 32 * 32 * 4];
        // Two simple traffic arrows. The bits are app-owned, not copied artwork.
        for y in 0..32_usize {
            for x in 0..32_usize {
                let down = ((8..13).contains(&x) && (5..24).contains(&y))
                    || ((21..28).contains(&y) && x.abs_diff(10) <= 27 - y);
                let up = ((21..26).contains(&x) && (8..27).contains(&y))
                    || ((4..11).contains(&y) && x.abs_diff(23) <= y - 4);
                if down || up {
                    let row = 31 - y;
                    mask[row * 4 + x / 8] &= !(0x80 >> (x % 8));
                    let offset = (row * 32 + x) * 4;
                    pixels[offset..offset + 4].copy_from_slice(if down {
                        &[193, 226, 77, 255]
                    } else {
                        &[255, 186, 129, 255]
                    });
                }
            }
        }
        // SAFETY: CreateIcon copies the AND/XOR buffers; it does not retain them.
        unsafe {
            let handle = CreateIcon(instance, 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr());
            if handle.is_null() {
                Self {
                    handle: LoadIconW(null_mut(), IDI_APPLICATION),
                    owned: false,
                }
            } else {
                Self {
                    handle,
                    owned: true,
                }
            }
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.owned && !self.handle.is_null() {
            unsafe {
                DestroyIcon(self.handle);
            }
        }
    }
}

pub fn run(settings: Settings) -> Result<(), String> {
    // SAFETY: this entire setup happens on the main UI thread. The state Box remains
    // alive until after DestroyWindow and the message loop have completed.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            return Err(last_error("GetModuleHandleW"));
        }
        let mutex = MutexHandle(CreateMutexW(
            null(),
            0,
            windows_sys::w!("Local\\TrafficMonitorRust.Main"),
        ));
        if mutex.0.is_null() {
            return Err(last_error("CreateMutexW"));
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let existing = FindWindowW(windows_sys::w!("TrafficMonitorRust.Window"), null());
            if !existing.is_null() {
                PostMessageW(existing, WM_SHOW_REQUEST, 0, 0);
            }
            return Ok(());
        }
        let icon = Icon::new(instance);
        let mut class: WNDCLASSEXW = zeroed();
        class.cbSize = size_of::<WNDCLASSEXW>() as u32;
        class.style = CS_DBLCLKS;
        class.lpfnWndProc = Some(window_proc);
        class.hInstance = instance;
        class.hIcon = icon.handle;
        class.hIconSm = icon.handle;
        class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        class.lpszClassName = windows_sys::w!("TrafficMonitorRust.Window");
        if RegisterClassExW(&class) == 0 {
            return Err(last_error("RegisterClassExW"));
        }
        let app = Box::new(RefCell::new(App::new(settings, icon.handle)));
        let state_ptr = (&*app as *const RefCell<App>).cast();
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.lpszClassName,
            windows_sys::w!("Traffic Monitor Rust"),
            WS_POPUP,
            0,
            0,
            360,
            256,
            null_mut(),
            null_mut(),
            instance,
            state_ptr,
        );
        if hwnd.is_null() {
            let error = last_error("CreateWindowExW");
            UnregisterClassW(class.lpszClassName, instance);
            return Err(error);
        }
        let dpi = GetDpiForWindow(hwnd);
        with_app(hwnd, |app| {
            app.dpi = if dpi == 0 { 96 } else { dpi };
            app.taskbar_created = RegisterWindowMessageW(windows_sys::w!("TaskbarCreated"));
        });
        apply_layout(hwnd, None);
        add_tray(hwnd);
        sync_taskbar(hwnd);
        SetTimer(hwnd, TIMER_TASKBAR, 5000, None);
        let configuration = app.borrow().settings.clone();
        match Worker::start(hwnd as isize, &configuration) {
            Ok(worker) => {
                app.borrow_mut().worker = Some(worker);
            }
            Err(error) => {
                remove_tray(hwnd);
                DestroyWindow(hwnd);
                UnregisterClassW(class.lpszClassName, instance);
                return Err(format!("Could not start the monitoring worker: {error}"));
            }
        }
        // By default the main window stays hidden. The taskbar readout and the
        // notification-area icon were created above and remain active.
        // If Explorer rejected the tray icon, add_tray() has already shown the
        // main window as a recovery path instead of hiding all controls.
        if IsWindowVisible(hwnd) != 0 {
            UpdateWindow(hwnd);
        }
        let mut message: MSG = zeroed();
        let result = loop {
            let received = GetMessageW(&mut message, null_mut(), 0, 0);
            if received == 0 {
                break Ok(());
            }
            if received == -1 {
                break Err(last_error("GetMessageW"));
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        };
        if IsWindow(hwnd) != 0 {
            remove_tray(hwnd);
            DestroyWindow(hwnd);
        }
        // Stop the worker while the Box is still alive, then destroy retained GDI resources.
        drop(app);
        UnregisterClassW(class.lpszClassName, instance);
        result
    }
}

fn last_error(operation: &str) -> String {
    format!("{operation}: {}", std::io::Error::last_os_error())
}

fn with_app<R>(hwnd: HWND, action: impl FnOnce(&mut App) -> R) -> Option<R> {
    // SAFETY: only our window class sets GWLP_USERDATA, and run owns the Box through
    // WM_NCDESTROY. Callers receive no reference that can outlive the borrow.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<App>;
        if ptr.is_null() {
            return None;
        }
        let mut app = (*ptr).try_borrow_mut().ok()?;
        Some(action(&mut app))
    }
}

fn read_app<R>(hwnd: HWND, action: impl FnOnce(&App) -> R) -> Option<R> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<App>;
        if ptr.is_null() {
            return None;
        }
        let app = (*ptr).try_borrow().ok()?;
        Some(action(&app))
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Every pointer below either originates from Win32 for this exact message, or is
    // the run-owned App pointer. No panic/unwrap is allowed across this ABI boundary.
    unsafe {
        if message == WM_NCCREATE {
            if lparam == 0 {
                return 0;
            }
            let creation = &*(lparam as *const CREATESTRUCTW);
            if creation.lpCreateParams.is_null() {
                return 0;
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, creation.lpCreateParams as isize);
            return 1;
        }
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        if message != 0 && read_app(hwnd, |app| app.taskbar_created == message).unwrap_or(false) {
            with_app(hwnd, |app| app.tray_added = false);
            add_tray(hwnd);
            sync_taskbar(hwnd);
            return 0;
        }
        match message {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut area: RECT = zeroed();
                GetClientRect(hwnd, &mut area);
                with_app(hwnd, |app| {
                    app.renderer.paint(
                        dc,
                        area,
                        app.dpi,
                        &app.settings,
                        &app.snapshot,
                        &app.graph,
                        app.paused,
                        app.local_error.as_deref(),
                    );
                });
                EndPaint(hwnd, &paint);
                0
            }
            WM_TIMER if wparam == TIMER_TASKBAR => {
                sync_taskbar(hwnd);
                0
            }
            WM_CITY_SELECTED => {
                if lparam != 0 {
                    let city = *Box::from_raw(lparam as *mut String);
                    if crate::config::valid_city(&city) {
                        with_app(hwnd, |app| { app.settings.weather_city = city; });
                        persist_settings(hwnd);
                        refresh_taskbar(hwnd);
                    }
                }
                0
            }
            WM_METRICS_READY => {
                let updated = with_app(hwnd, |app| {
                    let Some(snapshot) = app.worker.as_ref().and_then(Worker::take_latest) else {
                        return false;
                    };
                    if app.snapshot.adapter.as_ref().map(|a| a.id)
                        != snapshot.adapter.as_ref().map(|a| a.id)
                    {
                        app.graph.clear();
                    }
                    if !app.paused {
                        if app.graph.len() == HISTORY_CAPACITY {
                            app.graph.pop_front();
                        }
                        app.graph.push_back(GraphPoint {
                            down: snapshot.download_bps,
                            up: snapshot.upload_bps,
                        });
                    }
                    app.snapshot = snapshot;
                    true
                });
                if updated.is_none() {
                    // A rare synchronous reentry must not consume the only pending notification.
                    PostMessageW(hwnd, WM_METRICS_READY, 0, 0);
                } else if updated == Some(true) {
                    update_tooltip(hwnd, false);
                    refresh_taskbar(hwnd);
                    if IsWindowVisible(hwnd) != 0 {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                0
            }
            WM_HISTORY_READY => {
                // File associations may start a nested message loop; open only after the borrow ends.
                let result = with_app(hwnd, |app| {
                    app.worker.as_ref().and_then(Worker::take_export_result)
                });
                match result {
                    None => {
                        PostMessageW(hwnd, WM_HISTORY_READY, 0, 0);
                    }
                    Some(Some(Ok(path))) => {
                        if let Err(error) = super::open_export(&path) {
                            show_error(hwnd, &format!("History was exported, but Windows could not open it: {error}\n\n{}", path.display()));
                        }
                    }
                    Some(Some(Err(error))) => show_error(hwnd, &error),
                    Some(None) => {}
                }
                0
            }
            WM_TRAY => {
                let event = lparam as u32 & 0xffff;
                if event == WM_CONTEXTMENU || event == WM_RBUTTONUP {
                    show_menu(hwnd, None, true);
                } else if event == WM_LBUTTONDBLCLK
                    || event == NIN_SELECT
                    || event == (NIN_SELECT | NINF_KEY)
                {
                    show_window(hwnd);
                }
                0
            }
            WM_CONTEXTMENU | WM_RBUTTONUP => {
                let point = if message == WM_CONTEXTMENU {
                    let x = (lparam as u32 & 0xffff) as i16 as i32;
                    let y = ((lparam as u32 >> 16) & 0xffff) as i16 as i32;
                    if x == -1 && y == -1 {
                        None
                    } else {
                        Some(POINT { x, y })
                    }
                } else {
                    None
                };
                show_menu(hwnd, point, false);
                0
            }
            WM_LBUTTONDOWN => {
                ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                0
            }
            WM_LBUTTONDBLCLK => {
                execute_command(hwnd, ID_COMPACT, &[]);
                0
            }
            WM_ENTERSIZEMOVE => {
                with_app(hwnd, |app| app.settings.dock = false);
                0
            }
            WM_EXITSIZEMOVE => {
                let mut position: RECT = zeroed();
                if GetWindowRect(hwnd, &mut position) != 0 {
                    with_app(hwnd, |app| {
                        app.settings.x = position.left;
                        app.settings.y = position.top;
                    });
                    persist_settings(hwnd);
                }
                0
            }
            WM_DPICHANGED => {
                let dpi = (wparam & 0xffff) as u32;
                with_app(hwnd, |app| app.dpi = dpi.clamp(48, 768));
                let point = if lparam != 0 {
                    let suggested = &*(lparam as *const RECT);
                    Some(POINT {
                        x: suggested.left,
                        y: suggested.top,
                    })
                } else {
                    None
                };
                apply_layout(hwnd, point);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                apply_layout(hwnd, None);
                reposition_taskbar(hwnd);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_SIZE => {
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_KEYDOWN if wparam == 0x1b => {
                hide_window(hwnd);
                0
            }
            msg if msg == WM_APP + 44 => {
                reposition_taskbar(hwnd);
                0
            }
            WM_SHOW_REQUEST => {
                show_window(hwnd);
                0
            }
            WM_CLOSE => {
                hide_window(hwnd);
                0
            }
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION if wparam != 0 => {
                remove_tray(hwnd);
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_TASKBAR);
                destroy_taskbar(hwnd);
                // Stop publishing before HWND destruction completes. Drop can wait briefly,
                // so take the worker out first and end the RefCell borrow before dropping.
                let worker = with_app(hwnd, |app| app.worker.take()).flatten();
                drop(worker);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

fn apply_layout(hwnd: HWND, requested: Option<POINT>) {
    let Some((settings, dpi)) = read_app(hwnd, |app| (app.settings.clone(), app.dpi)) else {
        return;
    };
    unsafe {
        let place = requested.unwrap_or(POINT {
            x: settings.x,
            y: settings.y,
        });
        let unplaced = place.x == i32::MIN || place.y == i32::MIN;
        let monitor = if unplaced {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromPoint(place, MONITOR_DEFAULTTONEAREST)
        };
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let work = if GetMonitorInfoW(monitor, &mut info) != 0 {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        };
        let (logical_width, logical_height) = logical_size(&settings);
        let width = scale(logical_width, dpi).min((work.right - work.left).max(1));
        let height = scale(logical_height, dpi).min((work.bottom - work.top).max(1));
        let margin = scale(12, dpi);
        let (x, y) = if settings.dock || unplaced {
            (work.right - width - margin, work.bottom - height - margin)
        } else {
            (place.x, place.y)
        };
        let x = x.clamp(work.left, (work.right - width).max(work.left));
        let y = y.clamp(work.top, (work.bottom - height).max(work.top));
        // No App borrow is held: this call can synchronously send WM_SIZE / WM_DPICHANGED.
        let succeeded = SetWindowPos(
            hwnd,
            if settings.always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            },
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
        let position_error = if succeeded == 0 {
            Some(last_error("Could not position window"))
        } else {
            None
        };
        // A per-monitor DPI transition can reenter apply_layout; keep its actual final position.
        let mut actual: RECT = zeroed();
        let positioned = GetWindowRect(hwnd, &mut actual) != 0;
        with_app(hwnd, |app| {
            app.settings.x = if positioned { actual.left } else { x };
            app.settings.y = if positioned { actual.top } else { y };
            if let Some(error) = position_error {
                app.local_error = Some(error);
            }
        });
    }
}

fn show_window(hwnd: HWND) {
    apply_layout(hwnd, None);
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        InvalidateRect(hwnd, null(), 0);
    }
}

fn hide_window(hwnd: HWND) {
    if !read_app(hwnd, |app| app.tray_added).unwrap_or(false) {
        add_tray(hwnd);
    }
    if read_app(hwnd, |app| app.tray_added).unwrap_or(false) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    } else {
        let lang = read_app(hwnd, |app| app.settings.language).unwrap_or_default();
        show_error(hwnd, tr(lang, Key::TrayNotAvailable));
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data
}

fn add_tray(hwnd: HWND) {
    let Some(icon) = read_app(hwnd, |app| app.icon) else {
        return;
    };
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    data.hIcon = icon;
    data.uCallbackMessage = WM_TRAY;
    let lang = read_app(hwnd, |app| app.settings.language).unwrap_or_default();
    copy_wide(&mut data.szTip, tr(lang, Key::TrayHelp));
    unsafe {
        let added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
        if added {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        with_app(hwnd, |app| app.tray_added = added);
        if added {
            with_app(hwnd, |app| {
                if app
                    .local_error
                    .as_deref()
                    .is_some_and(|error| error == tr(app.settings.language, Key::TrayUnavailable))
                {
                    app.local_error = None;
                }
            });
            update_tooltip(hwnd, true);
        } else {
            with_app(hwnd, |app| {
                app.local_error = Some(tr(app.settings.language, Key::TrayUnavailable).to_owned())
            });
            // Explorer can broadcast TaskbarCreated before accepting icons. Keep a
            // reachable window instead of leaving a hidden app with no controls.
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

fn remove_tray(hwnd: HWND) {
    if read_app(hwnd, |app| app.tray_added).unwrap_or(false) {
        let data = tray_data(hwnd);
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
        with_app(hwnd, |app| app.tray_added = false);
    }
}

fn update_tooltip(hwnd: HWND, force: bool) {
    let next = with_app(hwnd, |app| {
        if !app.tray_added || (!force && app.last_tooltip_at.elapsed() < Duration::from_secs(1)) {
            return None;
        }
        let lang = app.settings.language;
        let text = if app.paused {
            tr(lang, Key::TrayPaused).to_owned()
        } else {
            let adapter = app
                .snapshot
                .adapter
                .as_ref()
                .map_or(tr(lang, Key::NoAdapter), |a| a.name.as_str());
            format!(
                "Traffic Monitor Rust\n↓ {}  ↑ {}\nCPU {}  RAM {}\n{}",
                format_rate(app.snapshot.download_bps, app.settings.bits),
                format_rate(app.snapshot.upload_bps, app.settings.bits),
                format_percent(app.snapshot.cpu_percent),
                format_percent(app.snapshot.memory.map(|m| m.percent)),
                adapter
            )
        };
        app.last_tooltip_at = Instant::now();
        if !force && text == app.last_tooltip {
            return None;
        }
        app.last_tooltip = text.clone();
        Some(text)
    })
    .flatten();
    if let Some(text) = next {
        let mut data = tray_data(hwnd);
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_wide(&mut data.szTip, &text);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

fn copy_wide(destination: &mut [u16], text: &str) {
    destination.fill(0);
    let limit = destination.len().saturating_sub(1);
    for (index, value) in text.encode_utf16().take(limit).enumerate() {
        destination[index] = value;
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DestroyMenu(self.0);
            }
        }
    }
}

fn append(menu: HMENU, id: u32, label: &str, checked: bool) {
    let label = wide(label);
    unsafe {
        AppendMenuW(
            menu,
            MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED },
            id as usize,
            label.as_ptr(),
        );
    }
}

fn separator(menu: HMENU) {
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    }
}

fn submenu(menu: HMENU, child: HMENU, label: &str) {
    let label = wide(label);
    unsafe {
        if AppendMenuW(menu, MF_POPUP, child as usize, label.as_ptr()) == 0 {
            // Ownership transfers to the parent menu only if AppendMenu succeeds.
            DestroyMenu(child);
        }
    }
}

fn show_menu(hwnd: HWND, requested: Option<POINT>, from_tray: bool) {
    let Some((settings, adapters, paused)) = read_app(hwnd, |app| {
        (
            app.settings.clone(),
            app.snapshot.adapters.clone(),
            app.paused,
        )
    }) else {
        return;
    };
    // Do not hold a RefCell borrow across TrackPopupMenuEx's nested message loop.
    unsafe {
        let menu = Menu(CreatePopupMenu());
        if menu.0.is_null() {
            return;
        }
        let lang = settings.language;
        append(menu.0, ID_SHOW, tr(lang, if IsWindowVisible(hwnd) != 0 {
            Key::HideWindow
        } else {
            Key::ShowWindow
        }), false);
        append(menu.0, ID_COMPACT, tr(lang, Key::CompactLayout), settings.compact);
        append(menu.0, ID_TOPMOST, tr(lang, Key::AlwaysOnTop), settings.always_on_top);
        let language_menu = CreatePopupMenu();
        if !language_menu.is_null() {
            for (i, option) in Language::ALL.iter().enumerate() {
                append(language_menu, ID_LANGUAGE_BASE + i as u32,
                    Language::NAMES[i], *option == lang);
            }
            submenu(menu.0, language_menu, tr(lang, Key::Language));
        }
        separator(menu.0);
        append(menu.0, ID_TASKBAR, tr(lang, Key::TaskbarEnable), settings.show_taskbar);
        append(menu.0, ID_TASKBAR_TRANSPARENT,
            tr(lang, Key::TaskbarTransparent), settings.taskbar_transparent);
        let metric_menu = CreatePopupMenu();
        if !metric_menu.is_null() {
            let keys = [
                Key::DownloadSpeed, Key::UploadSpeed, Key::CpuUsage, Key::RamUsage,
                Key::CpuTemperature, Key::GpuTemperature, Key::CityWeather,
            ];
            for (i, key) in keys.into_iter().enumerate() {
                append(metric_menu, ID_METRIC_BASE + i as u32, tr(lang, key),
                    settings.taskbar_metrics & (1 << i) != 0);
            }
            submenu(menu.0, metric_menu, tr(lang, Key::TaskbarMetrics));
        }
        let rate_menu = CreatePopupMenu();
        if !rate_menu.is_null() {
            for (i, label) in TaskbarRateUnit::LABELS.iter().enumerate() {
                append(rate_menu, ID_RATE_UNIT_BASE + i as u32, label,
                    settings.taskbar_rate_unit.index() == i);
            }
            submenu(menu.0, rate_menu, tr(lang, Key::NetworkSpeedUnit));
        }
        append(menu.0, ID_CITY, tr(lang, Key::SearchCity), false);
        let unit_menu = CreatePopupMenu();
        if !unit_menu.is_null() {
            append(unit_menu, ID_CELSIUS, tr(lang, Key::Celsius), !settings.fahrenheit);
            append(unit_menu, ID_FAHRENHEIT, tr(lang, Key::Fahrenheit), settings.fahrenheit);
            submenu(menu.0, unit_menu, tr(lang, Key::TemperatureUnit));
        }
        append(menu.0, ID_TEMPERATURE_HELP, tr(lang, Key::TemperatureHelp), false);
        let font_menu = CreatePopupMenu();
        if !font_menu.is_null() {
            append(font_menu, ID_FONT_AUTO, tr(lang, Key::FontAuto), settings.taskbar_font == "Auto");
            separator(font_menu);
            let mut font_indices: Vec<_> = (0..FONT_PRESETS.len()).collect();
            // Put the script-appropriate recommendation first in every language.
            font_indices.sort_by_key(|&i| if FONT_PRESETS[i] == lang.preferred_font() { 0 } else { 1 });
            for i in font_indices {
                append(font_menu, ID_FONT_BASE + i as u32, FONT_PRESETS[i],
                    settings.taskbar_font == FONT_PRESETS[i]);
            }
            separator(font_menu);
            let font_pick_label = if settings.taskbar_font == "Auto" ||
                FONT_PRESETS.contains(&settings.taskbar_font.as_str()) {
                tr(lang, Key::FontSelect).to_string()
            } else {
                format!("{} [{}]", tr(lang, Key::FontSelect), settings.taskbar_font)
            };
            append(font_menu, ID_FONT_PICK, &font_pick_label, false);
            submenu(menu.0, font_menu, tr(lang, Key::FontFamily));
        }
        let size_menu = CreatePopupMenu();
        if !size_menu.is_null() {
            for (i, size) in [10u8, 11, 12, 13, 14, 16, 18, 20].iter().enumerate() {
                append(size_menu, ID_FONT_SIZE_BASE + i as u32,
                    &format!("{} px", size), settings.taskbar_font_size == *size);
            }
            submenu(menu.0, size_menu, tr(lang, Key::FontSize));
        }
        append(menu.0, ID_DOCK, tr(lang, Key::Dock), settings.dock);
        separator(menu.0);
        let interfaces = CreatePopupMenu();
        let mut adapter_ids = Vec::with_capacity(adapters.len());
        if !interfaces.is_null() {
            append(interfaces, ID_AUTO, tr(lang, Key::AutoAdapter),
                settings.selection == AdapterSelection::Auto);
            separator(interfaces);
            for adapter in adapters.iter().take(1000) {
                let id = ID_ADAPTER + adapter_ids.len() as u32;
                adapter_ids.push((adapter.id, adapter.guid.clone()));
                let suffix = if adapter.is_up { "" } else { tr(lang, Key::Disconnected) };
                let name = adapter.name.replace('&', "&&");
                append(interfaces, id, &format!("{name}  {suffix}"),
                    settings.adapter_guid.as_deref().map_or(
                        settings.selection == AdapterSelection::Interface(adapter.id),
                        |guid| guid.eq_ignore_ascii_case(&adapter.guid),
                    ));
            }
            submenu(menu.0, interfaces, tr(lang, Key::NetworkAdapter));
        }
        let intervals = CreatePopupMenu();
        if !intervals.is_null() {
            let labels = [tr(lang, Key::IntervalFast), "500 ms",
                tr(lang, Key::IntervalBalanced), tr(lang, Key::IntervalLowPower)];
            for (i, value) in [250, 500, 1000, 2000].iter().enumerate() {
                append(intervals, ID_INTERVAL + i as u32, labels[i],
                    settings.interval_ms == *value);
            }
            submenu(menu.0, intervals, tr(lang, Key::UpdateInterval));
        }
        append(menu.0, ID_GRAPH, tr(lang, Key::ShowGraph), settings.show_graph);
        append(menu.0, ID_BITS, tr(lang, Key::ShowBits), settings.bits);
        append(menu.0, ID_THEME, tr(lang, Key::LightTheme), settings.theme == Theme::Light);
        append(menu.0, ID_PAUSE, tr(lang, Key::PauseMonitoring), paused);
        separator(menu.0);
        append(menu.0, ID_DETAILS, tr(lang, Key::Details), false);
        append(menu.0, ID_HISTORY, tr(lang, Key::ExportHistory), false);
        append(menu.0, ID_FOLDER, tr(lang, Key::OpenDataFolder), false);
        append(menu.0, ID_STARTUP, tr(lang, Key::StartWithWindows), super::startup_enabled());
        separator(menu.0);
        append(menu.0, ID_QUIT, tr(lang, Key::Exit), false);
        let mut point = requested.unwrap_or(POINT { x: 0, y: 0 });
        if requested.is_none() {
            GetCursorPos(&mut point);
        }
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenuEx(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            hwnd,
            null(),
        ) as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        // Explorer may reclaim the taskbar z-order while interacting with the menu.
        reposition_taskbar(hwnd);
        // A second queued reposition runs after this nested popup-menu loop ends.
        PostMessageW(hwnd, WM_APP + 44, 0, 0);
        if command != 0 {
            execute_command(hwnd, command, &adapter_ids);
        } else if from_tray {
            Shell_NotifyIconW(NIM_SETFOCUS, &tray_data(hwnd));
        }
    }
}

fn execute_command(hwnd: HWND, command: u32, adapter_ids: &[(u64, String)]) {
    match command {
        ID_QUIT => {
            persist_settings(hwnd);
            remove_tray(hwnd);
            unsafe {
                DestroyWindow(hwnd);
            }
            return;
        }
        ID_SHOW => {
            if unsafe { IsWindowVisible(hwnd) } != 0 {
                hide_window(hwnd);
            } else {
                show_window(hwnd);
            }
            return;
        }
        ID_STARTUP => {
            if let Err(error) = super::set_startup(!super::startup_enabled()) {
                let lang = read_app(hwnd, |app| app.settings.language).unwrap_or_default();
                show_error(hwnd, &format!("{}: {error}", tr(lang, Key::StartupError)));
            }
            return;
        }
        ID_FOLDER => {
            if let Err(error) = super::open_data_folder() {
                let lang = read_app(hwnd, |app| app.settings.language).unwrap_or_default();
                show_error(hwnd, &format!("{}: {error}", tr(lang, Key::FolderError)));
            }
            return;
        }
        ID_HISTORY => {
            with_app(hwnd, |app| {
                if let Some(worker) = app.worker.as_ref() {
                    worker.export_history();
                }
            });
            return;
        }
        ID_DETAILS => {
            show_details(hwnd);
            return;
        }
        ID_CITY => {
            open_city_window(hwnd);
            return;
        }
        ID_TEMPERATURE_HELP => {
            let lang = read_app(hwnd, |app| app.settings.language).unwrap_or_default();
            let message = format!("{}\n\n{}", tr(lang, Key::TemperatureHelpText),
                super::sensor_bridge::diagnostic());
            unsafe {
                MessageBoxW(hwnd, wide(&message).as_ptr(),
                    wide(tr(lang, Key::TemperatureHelp)).as_ptr(), MB_OK | MB_ICONINFORMATION);
            }
            return;
        }
        ID_FONT_PICK => {
            let Some((old, lang)) = read_app(hwnd, |app| (
                app.settings.taskbar_font.clone(), app.settings.language)) else { return; };
            if let Some(new_face) = super::font::choose_installed_font(hwnd, &old, lang) {
                with_app(hwnd, |app| app.settings.taskbar_font = new_face);
                apply_updated_settings(hwnd);
            }
            return;
        }
        _ => {}
    }
    let changed = with_app(hwnd, |app| {
        match command {
            ID_COMPACT => app.settings.compact = !app.settings.compact,
            ID_TOPMOST => app.settings.always_on_top = !app.settings.always_on_top,
            ID_DOCK => app.settings.dock = !app.settings.dock,
            ID_TASKBAR => app.settings.show_taskbar = !app.settings.show_taskbar,
            ID_TASKBAR_TRANSPARENT => app.settings.taskbar_transparent = !app.settings.taskbar_transparent,
            ID_CELSIUS => app.settings.fahrenheit = false,
            ID_FAHRENHEIT => app.settings.fahrenheit = true,
            cmd if (ID_METRIC_BASE..ID_METRIC_BASE + 7).contains(&cmd) => {
                app.settings.taskbar_metrics ^= 1 << (cmd - ID_METRIC_BASE);
            }
            ID_FONT_AUTO => app.settings.taskbar_font = "Auto".into(),
            cmd if (ID_FONT_BASE..ID_FONT_BASE + FONT_PRESETS.len() as u32).contains(&cmd) => {
                app.settings.taskbar_font = FONT_PRESETS[(cmd - ID_FONT_BASE) as usize].to_string();
            }
            cmd if (ID_LANGUAGE_BASE..ID_LANGUAGE_BASE + Language::ALL.len() as u32).contains(&cmd) => {
                app.settings.language = Language::ALL[(cmd - ID_LANGUAGE_BASE) as usize];
            }
            cmd if (ID_FONT_SIZE_BASE..ID_FONT_SIZE_BASE + 8).contains(&cmd) => {
                app.settings.taskbar_font_size = [10, 11, 12, 13, 14, 16, 18, 20][(cmd - ID_FONT_SIZE_BASE) as usize];
            }
            ID_GRAPH => app.settings.show_graph = !app.settings.show_graph,
            cmd if (ID_RATE_UNIT_BASE..ID_RATE_UNIT_BASE + TaskbarRateUnit::ALL.len() as u32).contains(&cmd) => {
                if let Some(unit) = TaskbarRateUnit::from_index((cmd - ID_RATE_UNIT_BASE) as usize) {
                    app.settings.taskbar_rate_unit = unit;
                }
            }
            ID_BITS => app.settings.bits = !app.settings.bits,
            ID_THEME => {
                app.settings.theme = if app.settings.theme == Theme::Dark {
                    Theme::Light
                } else {
                    Theme::Dark
                }
            }
            ID_AUTO => {
                app.settings.selection = AdapterSelection::Auto;
                app.settings.adapter_guid = None;
                app.graph.clear();
            }
            ID_PAUSE => {
                app.paused = !app.paused;
                if let Some(worker) = app.worker.as_ref() {
                    worker.set_paused(app.paused);
                }
                return true;
            }
            command if (ID_INTERVAL..ID_INTERVAL + 4).contains(&command) => {
                app.settings.interval_ms = [250, 500, 1000, 2000][(command - ID_INTERVAL) as usize];
                app.graph.clear();
            }
            command if command >= ID_ADAPTER => {
                let Some((id, guid)) = adapter_ids.get((command - ID_ADAPTER) as usize) else {
                    return false;
                };
                app.settings.selection = AdapterSelection::Interface(*id);
                app.settings.adapter_guid = Some(guid.clone());
                app.graph.clear();
            }
            _ => return false,
        }
        if let Some(worker) = app.worker.as_ref() {
            worker.update_settings(&app.settings);
        }
        app.local_error = None;
        true
    })
    .unwrap_or(false);
    if changed { apply_updated_settings(hwnd); }
}

fn apply_updated_settings(hwnd: HWND) {
    apply_layout(hwnd, None);
    persist_settings(hwnd);
    sync_taskbar(hwnd);
    refresh_taskbar(hwnd);
    update_tooltip(hwnd, true);
    unsafe { InvalidateRect(hwnd, null(), 0); }
}

fn persist_settings(hwnd: HWND) {
    let settings = read_app(hwnd, |app| app.settings.clone());
    if let Some(settings) = settings {
        if let Err(error) = settings.save() {
            with_app(hwnd, |app| {
                app.local_error = Some(format!("{}: {error}", tr(app.settings.language, Key::SettingsSaveError)))
            });
        }
    }
}

fn show_error(hwnd: HWND, message: &str) {
    let message = wide(message);
    // Modal calls are always made with no live App borrow.
    unsafe {
        MessageBoxW(
            hwnd,
            message.as_ptr(),
            windows_sys::w!("Traffic Monitor Rust"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn show_details(hwnd: HWND) {
    let Some((message, lang)) = read_app(hwnd, |app| {
        let snapshot = &app.snapshot;
        let lang = app.settings.language;
        let interface = snapshot.adapter.as_ref().map_or_else(
            || tr(lang, Key::NoActiveAdapter).to_owned(),
            |adapter| format!(
                "{}\n{}\n{}: {}\n{}: ↓ {}  ↑ {}",
                adapter.name, adapter.description,
                tr(lang, Key::InterfaceIndex), adapter.index,
                tr(lang, Key::Link),
                format_rate(Some(adapter.receive_link_speed as f64 / 8.0), true),
                format_rate(Some(adapter.transmit_link_speed as f64 / 8.0), true),
            ),
        );
        let memory = snapshot.memory.map_or_else(
            || tr(lang, Key::Unavailable).to_owned(),
            |memory| format!("{} / {}",
                crate::formatting::format_bytes(memory.used_bytes),
                crate::formatting::format_bytes(memory.total_bytes)),
        );
        let message = format!(
            "{interface}\n\n{}: {memory}\n{}: ↓ {}  ↑ {}\n{}: ↓ {}  ↑ {}\n\n{}\n\n{}",
            tr(lang, Key::PhysicalRam), tr(lang, Key::ThisSession),
            crate::formatting::format_bytes(snapshot.session_download),
            crate::formatting::format_bytes(snapshot.session_upload),
            tr(lang, Key::Today),
            crate::formatting::format_bytes(snapshot.today_download),
            crate::formatting::format_bytes(snapshot.today_upload),
            snapshot.error.as_deref().unwrap_or(tr(lang, Key::MonitoringAvailable)),
            tr(lang, Key::DetailsNote),
        );
        (message, lang)
    }) else { return; };
    unsafe {
        MessageBoxW(hwnd, wide(&message).as_ptr(), wide(tr(lang, Key::DetailsTitle)).as_ptr(),
            MB_OK | MB_ICONINFORMATION);
    }
}

// A dedicated taskbar UI thread owns the child HWND, keeping Explorer's
// input queue isolated from the main application's menus, dialogs and disk IO.
fn destroy_taskbar(hwnd: HWND) {
    // Dropping the handle posts WM_CLOSE to its owning thread asynchronously.
    with_app(hwnd, |app| app.taskbar_window = None);
}

fn sync_taskbar(hwnd: HWND) {
    let enabled = read_app(hwnd, |app| app.settings.show_taskbar).unwrap_or(false);
    if !enabled { destroy_taskbar(hwnd); return; }
    let existing = read_app(hwnd, |app| app.taskbar_window.as_ref().map(|h| h.window()))
        .flatten().unwrap_or(null_mut());
    if !existing.is_null() {
        let attached = unsafe {
            let tray = FindWindowW(windows_sys::w!("Shell_TrayWnd"), null_mut());
            !tray.is_null() && IsWindow(existing) != 0 && GetParent(existing) == tray
        };
        if attached { reposition_taskbar(hwnd); return; }
        destroy_taskbar(hwnd);
    }
    let handle = read_app(hwnd, |app| {
        super::taskbar::create(hwnd, &app.snapshot, &app.settings)
    }).flatten();
    if let Some(handle) = handle {
        with_app(hwnd, |app| app.taskbar_window = Some(handle));
    }
}

fn reposition_taskbar(hwnd: HWND) {
    read_app(hwnd, |app| {
        if let Some(handle) = app.taskbar_window.as_ref() {
            super::taskbar::position(handle);
        }
    });
}

fn refresh_taskbar(hwnd: HWND) {
    read_app(hwnd, |app| {
        if let Some(handle) = app.taskbar_window.as_ref() {
            super::taskbar::update(handle, &app.snapshot, &app.settings);
        }
    });
}

// Search city in a native Unicode dialog. Child controls use a locale-appropriate
// UI font, retained until the dialog is destroyed (WM_NCDESTROY).
const CITY_CLASS: *const u16 = windows_sys::w!("TrafficMonitorRust.CityInput");
const CITY_EDIT: i32 = 501;
const CITY_OK: i32 = 502;
const CITY_CANCEL: i32 = 503;
struct CityDialogData { owner: HWND, font: HFONT }

fn open_city_window(owner: HWND) {
    unsafe {
        let lang = read_app(owner, |app| app.settings.language).unwrap_or_default();
        let instance = GetModuleHandleW(null_mut());
        let mut cls: WNDCLASSEXW = zeroed();
        cls.cbSize = size_of::<WNDCLASSEXW>() as u32;
        cls.lpfnWndProc = Some(city_proc);
        cls.hInstance = instance;
        cls.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        cls.lpszClassName = CITY_CLASS;
        if RegisterClassExW(&cls) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return;
        }
        let dpi = GetDpiForWindow(owner).max(96);
        let dialog = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_DLGMODALFRAME,
            CITY_CLASS, wide(tr(lang, Key::CityDialogTitle)).as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT, CW_USEDEFAULT, scale(490, dpi), scale(180, dpi),
            owner, null_mut(), instance, null_mut(),
        );
        if dialog.is_null() { return; }
        let data = Box::into_raw(Box::new(CityDialogData { owner, font: null_mut() }));
        SetWindowLongPtrW(dialog, GWLP_USERDATA, data as isize);
        let face = wide(lang.preferred_font());
        let font = CreateFontW(-16, 0, 0, 0, FW_NORMAL as i32,
            0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32, face.as_ptr());
        (*data).font = font;
        let text = CreateWindowExW(0, windows_sys::w!("STATIC"),
            wide(tr(lang, Key::CityPrompt)).as_ptr(),
            WS_CHILD | WS_VISIBLE, scale(14, dpi), scale(14, dpi), scale(450, dpi), scale(25, dpi),
            dialog, null_mut(), instance, null_mut());
        let edit = CreateWindowExW(WS_EX_CLIENTEDGE, windows_sys::w!("EDIT"),
            windows_sys::w!(""), WS_CHILD | WS_VISIBLE | WS_TABSTOP | (ES_AUTOHSCROLL as u32),
            scale(14, dpi), scale(44, dpi), scale(446, dpi), scale(29, dpi),
            dialog, CITY_EDIT as usize as HWND, instance, null_mut());
        let old = read_app(owner, |app| app.settings.weather_city.clone()).unwrap_or_default();
        SetWindowTextW(edit, wide(&old).as_ptr());
        let ok = CreateWindowExW(0, windows_sys::w!("BUTTON"),
            wide(tr(lang, Key::CitySearchSave)).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            scale(240, dpi), scale(89, dpi), scale(124, dpi), scale(31, dpi),
            dialog, CITY_OK as usize as HWND, instance, null_mut());
        let cancel = CreateWindowExW(0, windows_sys::w!("BUTTON"),
            wide(tr(lang, Key::Cancel)).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            scale(374, dpi), scale(89, dpi), scale(86, dpi), scale(31, dpi),
            dialog, CITY_CANCEL as usize as HWND, instance, null_mut());
        if !font.is_null() {
            for child in [text, edit, ok, cancel] {
                if !child.is_null() {
                    SendMessageW(child, WM_SETFONT, font as usize, 1);
                }
            }
        }
        ShowWindow(dialog, SW_SHOW);
        SetForegroundWindow(dialog);
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(edit);
    }
}

unsafe extern "system" fn city_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                if id == CITY_CANCEL { DestroyWindow(hwnd); return 0; }
                if id == CITY_OK {
                    let edit = GetDlgItem(hwnd, CITY_EDIT);
                    let len = GetWindowTextLengthW(edit);
                    if !(0..=120).contains(&len) { return 0; }
                    let mut buffer = vec![0u16; len as usize + 1];
                    GetWindowTextW(edit, buffer.as_mut_ptr(), buffer.len() as i32);
                    let city = String::from_utf16_lossy(&buffer[..len as usize]).trim().to_string();
                    if !crate::config::valid_city(&city) { return 0; }
                    let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const CityDialogData;
                    let owner = if data.is_null() { null_mut() } else { (*data).owner };
                    if !owner.is_null() && IsWindow(owner) != 0 {
                        let ptr = Box::into_raw(Box::new(city));
                        if PostMessageW(owner, WM_CITY_SELECTED, 0, ptr as isize) == 0 {
                            drop(Box::from_raw(ptr));
                        }
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => { DestroyWindow(hwnd); 0 }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CityDialogData;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !ptr.is_null() {
                    let data = Box::from_raw(ptr);
                    if !data.font.is_null() { DeleteObject(data.font as HGDIOBJ); }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
