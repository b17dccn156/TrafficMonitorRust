//! Small, synchronous Windows queries. The application calls these on its
//! sampling worker, never on the window-message thread.

use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{addr_of, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, GetIpForwardTable2, GetIpInterfaceEntry,
    InitializeIpInterfaceEntry, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2, MIB_IF_TABLE2,
    MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

use crate::metrics::{
    format_interface_guid, CpuTimes, CpuTracker, NetworkCounters, NetworkTracker,
};
use crate::model::{Adapter, AdapterSelection, MemoryInfo, Snapshot};

const ADAPTER_REFRESH: Duration = Duration::from_secs(10);
const ERROR_REFRESH_BACKOFF: Duration = Duration::from_secs(2);

/// Owns an IP Helper table allocation, including all early-return paths.
struct MibAllocation(*mut c_void);

impl Drop for MibAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: every instance is constructed from an IP Helper allocated
            // table and freed exactly once, after all borrowed rows are gone.
            unsafe { FreeMibTable(self.0) };
        }
    }
}

pub struct Sampler {
    selection: AdapterSelection,
    preferred_guid: Option<String>,
    adapters: Arc<[Adapter]>,
    automatic_id: Option<u64>,
    last_refresh: Option<Instant>,
    last_sample: Option<Instant>,
    needs_refresh: bool,
    cache_error: Option<String>,
    network: NetworkTracker,
    cpu: CpuTracker,
    session_download: u64,
    session_upload: u64,
}

impl Sampler {
    pub fn new(selection: AdapterSelection) -> Self {
        Self {
            selection,
            preferred_guid: None,
            adapters: Arc::from([]),
            automatic_id: None,
            last_refresh: None,
            last_sample: None,
            needs_refresh: true,
            cache_error: None,
            network: NetworkTracker::default(),
            cpu: CpuTracker::default(),
            session_download: 0,
            session_upload: 0,
        }
    }

    pub fn set_selection(&mut self, selection: AdapterSelection) {
        if self.selection != selection {
            self.selection = selection;
            self.network.reset();
            self.needs_refresh = true;
        }
    }

    pub fn set_preferred_guid(&mut self, guid: Option<String>) {
        let guid = guid.map(|value| value.to_ascii_lowercase());
        if self.preferred_guid != guid {
            self.preferred_guid = guid;
            self.network.reset();
            self.needs_refresh = true;
        }
    }

    /// A pause/resume discards baselines, but does not erase session history.
    pub fn reset_baselines(&mut self) {
        self.network.reset();
        self.cpu.reset();
        self.last_sample = None;
        self.needs_refresh = true;
    }

    pub fn refresh_adapters(&mut self) {
        self.last_refresh = Some(Instant::now());
        self.needs_refresh = false;
        match enumerate_adapters() {
            Ok(adapters) => {
                self.automatic_id = choose_automatic_adapter(&adapters);
                self.adapters = Arc::from(adapters);
                self.cache_error = None;
            }
            Err(error) => {
                // A cached identity may still be usable. GetIfEntry2 below
                // determines whether current metrics are actually available.
                self.cache_error = Some(format!("Adapter discovery: {error}"));
                self.needs_refresh = true;
            }
        }
    }

    pub fn sample(&mut self) -> Snapshot {
        let refresh_due = self.last_refresh.is_none_or(|last| {
            let elapsed = last.elapsed();
            elapsed >= ADAPTER_REFRESH || (self.needs_refresh && elapsed >= ERROR_REFRESH_BACKOFF)
        });
        if refresh_due {
            self.refresh_adapters();
        }

        let now = Instant::now();
        let elapsed = self
            .last_sample
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.last_sample = Some(now);
        let mut snapshot = Snapshot {
            sampled_at: now,
            elapsed,
            adapters: Arc::clone(&self.adapters),
            ..Snapshot::default()
        };
        let mut errors: Vec<String> = Vec::new();
        if let Some(error) = &self.cache_error {
            errors.push(error.clone());
        }

        let preferred_guid = match self.selection {
            AdapterSelection::Auto => None,
            AdapterSelection::Interface(_) => self.preferred_guid.as_deref(),
        };
        let selected_id =
            self.selection
                .resolve_id(preferred_guid, self.automatic_id, &self.adapters);
        match selected_id {
            Some(id) => match read_interface(id, preferred_guid) {
                Ok(row) => {
                    let mut adapter = self
                        .adapters
                        .iter()
                        .find(|item| item.id == id)
                        .cloned()
                        .unwrap_or_else(|| adapter_from_row(&row));
                    adapter.is_up = row.OperStatus == IfOperStatusUp;
                    adapter.receive_link_speed = row.ReceiveLinkSpeed;
                    adapter.transmit_link_speed = row.TransmitLinkSpeed;
                    snapshot.adapter = Some(adapter);
                    if row.OperStatus == IfOperStatusUp {
                        let rate = self.network.observe(
                            NetworkCounters {
                                interface_id: id,
                                received: row.InOctets,
                                sent: row.OutOctets,
                            },
                            Instant::now(),
                        );
                        snapshot.download_bps = rate.download_bps;
                        snapshot.upload_bps = rate.upload_bps;
                        snapshot.received_delta = rate.received_delta;
                        snapshot.sent_delta = rate.sent_delta;
                        snapshot.elapsed = rate.elapsed;
                        self.session_download =
                            self.session_download.saturating_add(rate.received_delta);
                        self.session_upload = self.session_upload.saturating_add(rate.sent_delta);
                    } else {
                        self.network.reset();
                        self.needs_refresh = true;
                        errors.push("Network adapter is disconnected".to_owned());
                    }
                }
                Err(error) => {
                    self.network.reset();
                    self.needs_refresh = true;
                    errors.push(format!("Network adapter unavailable: {error}"));
                }
            },
            None => {
                self.network.reset();
                if preferred_guid.is_some() {
                    self.needs_refresh = true;
                    errors.push(
                        "Selected network adapter unavailable (saved GUID not found)".to_owned(),
                    );
                } else {
                    errors.push("No active network adapter".to_owned());
                }
            }
        }

        match read_cpu_times() {
            Ok(times) => snapshot.cpu_percent = self.cpu.observe(times, Instant::now()),
            Err(error) => {
                self.cpu.reset();
                errors.push(format!("CPU: {error}"));
            }
        }
        match read_memory() {
            Ok(memory) => snapshot.memory = Some(memory),
            Err(error) => errors.push(format!("Memory: {error}")),
        }
        snapshot.session_download = self.session_download;
        snapshot.session_upload = self.session_upload;
        snapshot.sampled_at = Instant::now();
        snapshot.error = if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        };
        snapshot
    }
}

fn wide_string(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn adapter_from_row(row: &MIB_IF_ROW2) -> Adapter {
    let description = wide_string(&row.Description);
    let alias = wide_string(&row.Alias);
    Adapter {
        // SAFETY: NET_LUID's Value member is the complete 64-bit representation
        // returned and initialized by the IP Helper API.
        id: unsafe { row.InterfaceLuid.Value },
        guid: guid_string(&row.InterfaceGuid),
        index: row.InterfaceIndex,
        name: if alias.is_empty() {
            description.clone()
        } else {
            alias
        },
        description,
        is_up: row.OperStatus == IfOperStatusUp,
        is_hardware: row.InterfaceAndOperStatusFlags._bitfield & 1 != 0,
        receive_link_speed: row.ReceiveLinkSpeed,
        transmit_link_speed: row.TransmitLinkSpeed,
    }
}

fn enumerate_adapters() -> io::Result<Vec<Adapter>> {
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    // SAFETY: table is a valid out-pointer. Successful allocation is held by
    // MibAllocation and remains alive until all rows have been copied.
    let status = unsafe { GetIfTable2(&mut table) };
    let _allocation = MibAllocation(table.cast());
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if table.is_null() {
        return Err(io::Error::other("GetIfTable2 returned a null table"));
    }
    // SAFETY: the OS supplies NumEntries consecutive repr(C) rows. Taking the
    // address of Table respects SDK padding between NumEntries and the rows.
    let rows = unsafe {
        std::slice::from_raw_parts(
            addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let mut adapters: Vec<Adapter> = rows
        .iter()
        .filter(|row| row.Type != IF_TYPE_SOFTWARE_LOOPBACK)
        // Filter-layer interfaces duplicate the underlying NIC counters.
        .filter(|row| row.InterfaceAndOperStatusFlags._bitfield & 2 == 0)
        .map(adapter_from_row)
        .collect();
    adapters.sort_by_key(|adapter| (!adapter.is_up, !adapter.is_hardware, adapter.index));
    Ok(adapters)
}

/// Auto is intentionally one interface: choose the lowest effective metric
/// among usable default routes, otherwise the first up hardware interface.
/// Split-tunnel VPNs and simultaneously used NICs can require manual selection.
fn choose_automatic_adapter(adapters: &[Adapter]) -> Option<u64> {
    default_route_adapter(adapters).or_else(|| {
        adapters
            .iter()
            .filter(|adapter| adapter.is_up)
            .min_by_key(|adapter| (!adapter.is_hardware, adapter.index))
            .map(|adapter| adapter.id)
    })
}

fn default_route_adapter(adapters: &[Adapter]) -> Option<u64> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = null_mut();
    // SAFETY: valid out-pointer; both IPv4 and IPv6 are requested. No packets
    // are sent: this only reads the local route table.
    let status = unsafe { GetIpForwardTable2(AF_UNSPEC, &mut table) };
    let _allocation = MibAllocation(table.cast());
    if status != 0 || table.is_null() {
        return None;
    }
    // SAFETY: the OS owns a valid table, and its allocation outlives rows.
    let rows = unsafe {
        std::slice::from_raw_parts(
            addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let mut best: Option<(u64, bool, u32, u64)> = None;
    for route in rows {
        if route.DestinationPrefix.PrefixLength != 0
            || route.Loopback != 0
            || route.ValidLifetime == 0
        {
            continue;
        }
        // SAFETY: both union members are initialized representations from the
        // returned route. si_family is present at the start of both variants.
        let (id, family) = unsafe {
            (
                route.InterfaceLuid.Value,
                route.DestinationPrefix.Prefix.si_family,
            )
        };
        let Some(adapter) = adapters
            .iter()
            .find(|adapter| adapter.id == id && adapter.is_up)
        else {
            continue;
        };
        // SAFETY: this SDK POD structure accepts all-zero initialization; the
        // SDK initializer then sets documented defaults before the query.
        let mut interface: MIB_IPINTERFACE_ROW = unsafe { zeroed() };
        unsafe { InitializeIpInterfaceEntry(&mut interface) };
        interface.Family = family;
        interface.InterfaceLuid = route.InterfaceLuid;
        // SAFETY: writable SDK structure with Family and LUID initialized.
        if unsafe { GetIpInterfaceEntry(&mut interface) } != 0 {
            continue;
        }
        let effective_metric = u64::from(route.Metric) + u64::from(interface.Metric);
        let candidate = (effective_metric, !adapter.is_hardware, adapter.index, id);
        if best.is_none_or(|previous| candidate < previous) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, _, id)| id)
}

fn guid_string(guid: &windows_sys::core::GUID) -> String {
    format_interface_guid(guid.data1, guid.data2, guid.data3, guid.data4)
}

fn read_interface(id: u64, preferred_guid: Option<&str>) -> io::Result<MIB_IF_ROW2> {
    // SAFETY: MIB_IF_ROW2 is a plain SDK structure whose input contract is
    // zero-initialized members plus a nonzero InterfaceLuid or InterfaceIndex.
    let mut row: MIB_IF_ROW2 = unsafe { zeroed() };
    row.InterfaceLuid.Value = id;
    // SAFETY: row is valid writable storage with the requested identity set.
    let status = unsafe { GetIfEntry2(&mut row) };
    if status != 0 {
        Err(io::Error::from_raw_os_error(status as i32))
    } else if preferred_guid
        .is_some_and(|expected| !guid_string(&row.InterfaceGuid).eq_ignore_ascii_case(expected))
    {
        // Discovery is cached, so also verify the identity of the live row:
        // an old LUID must not accidentally monitor a newly created adapter.
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Selected adapter GUID no longer matches its runtime LUID",
        ))
    } else {
        Ok(row)
    }
}

fn filetime_ticks(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

fn read_cpu_times() -> io::Result<CpuTimes> {
    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = idle;
    let mut user = idle;
    // SAFETY: all pointers refer to live writable FILETIME structures.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(CpuTimes {
        idle: filetime_ticks(idle),
        kernel: filetime_ticks(kernel),
        user: filetime_ticks(user),
    })
}

fn read_memory() -> io::Result<MemoryInfo> {
    // SAFETY: MEMORYSTATUSEX is an SDK POD; dwLength is the required input.
    let mut memory: MEMORYSTATUSEX = unsafe { zeroed() };
    memory.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: writable structure of the size indicated by dwLength.
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if memory.ullTotalPhys == 0 || memory.ullAvailPhys > memory.ullTotalPhys {
        return Err(io::Error::other("Invalid physical-memory counters"));
    }
    let used = memory.ullTotalPhys - memory.ullAvailPhys;
    Ok(MemoryInfo {
        used_bytes: used,
        total_bytes: memory.ullTotalPhys,
        percent: 100.0 * used as f64 / memory.ullTotalPhys as f64,
    })
}
