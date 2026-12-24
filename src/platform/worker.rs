use super::metrics::Sampler;
use crate::{
    config::{data_dir, Settings},
    history::HistoryStore,
    model::{AdapterSelection, Snapshot},
};
use std::path::PathBuf;
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_METRICS_READY: u32 = WM_APP + 1;
pub const WM_HISTORY_READY: u32 = WM_APP + 2;

enum Command {
    Settings {
        interval_ms: u32,
        selection: AdapterSelection,
        adapter_guid: Option<String>,
    },
    Pause(bool),
    ExportHistory,
    Stop,
}

#[derive(Default)]
struct Slot {
    snapshot: Option<Snapshot>,
    notified: bool,
}

struct Shared {
    slot: Mutex<Slot>,
    alive: AtomicBool,
    hwnd: isize,
    export: Mutex<Option<Result<PathBuf, String>>>,
}

impl Shared {
    fn publish_export(&self, result: Result<PathBuf, String>) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        *self.export.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        // SAFETY: the value is an opaque UI-owned handle, and this is asynchronous.
        if self.alive.load(Ordering::Acquire) {
            unsafe {
                PostMessageW(self.hwnd as _, WM_HISTORY_READY, 0, 0);
            }
        }
    }
    fn publish(&self, snapshot: Snapshot) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        let notify = {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.snapshot = Some(snapshot);
            if slot.notified {
                false
            } else {
                slot.notified = true;
                true
            }
        };
        if notify && self.alive.load(Ordering::Acquire) {
            // SAFETY: HWND is an opaque value owned by the UI thread; PostMessage is asynchronous.
            // Drop marks the worker dead and waits briefly; a stuck worker owns
            // its Arc until completion even if the JoinHandle is detached.
            if unsafe { PostMessageW(self.hwnd as _, WM_METRICS_READY, 0, 0) } == 0 {
                self.slot.lock().unwrap_or_else(|e| e.into_inner()).notified = false;
            }
        }
    }
}

pub struct Worker {
    sender: Sender<Command>,
    shared: Arc<Shared>,
    join: Option<JoinHandle<()>>,
    finished: Receiver<()>,
}

impl Worker {
    pub fn start(hwnd: isize, settings: &Settings) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let (finished_sender, finished) = mpsc::channel();
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            alive: AtomicBool::new(true),
            hwnd,
            export: Mutex::new(None),
        });
        let output = shared.clone();
        let initial = settings.clone();
        let join = thread::Builder::new()
            .name("metrics".into())
            .spawn(move || {
                let mut interval =
                    Duration::from_millis(initial.interval_ms.clamp(250, 2000) as u64);
                let mut selection = initial.selection;
                let mut preferred_guid = initial.adapter_guid.clone();
                let mut sampler = Sampler::new(selection);
                sampler.set_preferred_guid(preferred_guid.clone());
                let mut history_error = None;
                let mut history = match HistoryStore::load(&data_dir().join("traffic-history.csv"))
                {
                    Ok(history) => Some(history),
                    Err(error) => {
                        history_error = Some(format!("History disabled: {error}"));
                        None
                    }
                };
                let mut paused = false;
                let mut next = Instant::now();
                let mut previous_date = local_date();
                let mut last = Snapshot::default();
                let mut export_index = 0u64;
                loop {
                    let command = if paused {
                        match receiver.recv() {
                            Ok(command) => Some(command),
                            Err(_) => break,
                        }
                    } else {
                        match receiver.recv_timeout(next.saturating_duration_since(Instant::now()))
                        {
                            Ok(command) => Some(command),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    match command {
                        Some(Command::Stop) => break,
                        Some(Command::ExportHistory) => {
                            export_index = export_index.saturating_add(1);
                            let result = match &history {
                                Some(history) => {
                                    let timestamp = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_millis();
                                    let path = data_dir().join("exports").join(format!(
                                        "traffic-history-{timestamp}-{export_index}.csv"
                                    ));
                                    history
                                        .export(&path)
                                        .map(|()| path)
                                        .map_err(|e| format!("History export failed: {e}"))
                                }
                                None => Err(history_error
                                    .clone()
                                    .unwrap_or_else(|| "History is unavailable".into())),
                            };
                            output.publish_export(result);
                            continue;
                        }
                        Some(Command::Settings {
                            interval_ms,
                            selection: chosen,
                            adapter_guid: chosen_guid,
                        }) => {
                            let updated =
                                Duration::from_millis(interval_ms.clamp(250, 2000) as u64);
                            if chosen != selection || chosen_guid != preferred_guid {
                                selection = chosen;
                                preferred_guid = chosen_guid;
                                sampler.set_selection(selection);
                                sampler.set_preferred_guid(preferred_guid.clone());
                                next = Instant::now();
                            }
                            if updated != interval {
                                interval = updated;
                                next = Instant::now() + interval;
                            }
                            continue;
                        }
                        Some(Command::Pause(value)) => {
                            paused = value;
                            sampler.reset_baselines();
                            if paused {
                                flush_history(&mut history, &mut history_error);
                                last.download_bps = None;
                                last.upload_bps = None;
                                last.cpu_percent = None;
                                last.memory = None;
                                last.error = Some("Monitoring paused".into());
                                output.publish(last.clone());
                            } else {
                                next = Instant::now();
                            }
                            continue;
                        }
                        None => {}
                    }
                    let mut snapshot = sampler.sample();
                    let date = local_date();
                    if let Some(history) = history.as_mut() {
                        history.add(&date, snapshot.received_delta, snapshot.sent_delta);
                        let day = history.today(&date);
                        snapshot.today_download = day.download;
                        snapshot.today_upload = day.upload;
                    }
                    // Persist history only on pause, day rollover or clean exit.
                    // There are no periodic writes while monitoring runs.
                    if date != previous_date {
                        flush_history(&mut history, &mut history_error);
                    }
                    previous_date = date;
                    if let Some(error) = &history_error {
                        snapshot.error = Some(match snapshot.error {
                            Some(e) => format!("{e}; {error}"),
                            None => error.clone(),
                        });
                    }
                    last = snapshot.clone();
                    output.publish(snapshot);
                    // Slow samplers never trigger a burst of catch-up polls.
                    next = Instant::now() + interval;
                }
                flush_history(&mut history, &mut history_error);
                let _ = finished_sender.send(());
            })?;
        Ok(Self {
            sender,
            shared,
            join: Some(join),
            finished,
        })
    }

    pub fn take_latest(&self) -> Option<Snapshot> {
        let mut slot = self.shared.slot.lock().unwrap_or_else(|e| e.into_inner());
        slot.notified = false;
        slot.snapshot.take()
    }

    pub fn update_settings(&self, settings: &Settings) {
        let _ = self.sender.send(Command::Settings {
            interval_ms: settings.interval_ms,
            selection: settings.selection,
            adapter_guid: settings.adapter_guid.clone(),
        });
    }

    pub fn set_paused(&self, value: bool) {
        let _ = self.sender.send(Command::Pause(value));
    }

    pub fn export_history(&self) {
        let _ = self.sender.send(Command::ExportHistory);
    }

    pub fn take_export_result(&self) -> Option<Result<PathBuf, String>> {
        self.shared
            .export
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.alive.store(false, Ordering::Release);
        let _ = self.sender.send(Command::Stop);
        if let Some(join) = self.join.take() {
            // A faulty NIC driver or filesystem must not trap the window thread
            // forever during exit. The worker owns all its data and checks alive
            // before posting, so detaching after this grace period is safe.
            let finished = self.finished.recv_timeout(Duration::from_secs(2)).is_ok();
            if finished || join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

fn local_date() -> String {
    // SAFETY: GetLocalTime completely initializes this SYSTEMTIME output.
    let time = unsafe {
        let mut time = std::mem::zeroed();
        GetLocalTime(&mut time);
        time
    };
    format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
}

fn flush_history(history: &mut Option<HistoryStore>, error: &mut Option<String>) {
    if let Some(history) = history {
        *error = history
            .flush()
            .err()
            .map(|e| format!("History save failed: {e}"));
    }
}
