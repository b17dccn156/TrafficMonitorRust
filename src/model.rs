use std::sync::Arc;
use std::time::{Duration, Instant};

pub const HISTORY_CAPACITY: usize = 120;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdapterSelection {
    #[default]
    Auto,
    Interface(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub id: u64,
    /// Canonical interface GUID. Unlike a runtime LUID/index, this identifies
    /// the user's saved adapter selection across normal Windows restarts.
    pub guid: String,
    pub index: u32,
    pub name: String,
    pub description: String,
    pub is_up: bool,
    pub is_hardware: bool,
    pub receive_link_speed: u64,
    pub transmit_link_speed: u64,
}

impl AdapterSelection {
    /// A saved GUID is authoritative: an old LUID is never a fallback for a
    /// missing GUID. LUID-only selections remain available for diagnostics and
    /// migration from early configuration files.
    pub fn resolve_id(
        self,
        preferred_guid: Option<&str>,
        automatic_id: Option<u64>,
        adapters: &[Adapter],
    ) -> Option<u64> {
        match self {
            Self::Auto => automatic_id,
            Self::Interface(old_id) => match preferred_guid {
                Some(guid) => adapters
                    .iter()
                    .find(|adapter| adapter.guid.eq_ignore_ascii_case(guid))
                    .map(|adapter| adapter.id),
                None => Some(old_id),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryInfo {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub sampled_at: Instant,
    pub elapsed: Duration,
    pub adapter: Option<Adapter>,
    pub adapters: Arc<[Adapter]>,
    pub download_bps: Option<f64>,
    pub upload_bps: Option<f64>,
    pub cpu_percent: Option<f64>,
    pub memory: Option<MemoryInfo>,
    pub received_delta: u64,
    pub sent_delta: u64,
    pub session_download: u64,
    pub session_upload: u64,
    pub today_download: u64,
    pub today_upload: u64,
    pub error: Option<String>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            sampled_at: Instant::now(),
            elapsed: Duration::ZERO,
            adapter: None,
            adapters: Arc::from([]),
            download_bps: None,
            upload_bps: None,
            cpu_percent: None,
            memory: None,
            received_delta: 0,
            sent_delta: 0,
            session_download: 0,
            session_upload: 0,
            today_download: 0,
            today_upload: 0,
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_guid_resolves_new_luid_and_never_falls_back_to_reused_old_id() {
        let adapter = Adapter {
            id: 20,
            guid: "12345678-9abc-def0-1234-567890abcdef".into(),
            index: 7,
            name: "Ethernet".into(),
            description: "Adapter".into(),
            is_up: true,
            is_hardware: true,
            receive_link_speed: 1_000_000_000,
            transmit_link_speed: 1_000_000_000,
        };
        let adapters = [adapter];
        let selection = AdapterSelection::Interface(10);
        assert_eq!(
            selection.resolve_id(
                Some("12345678-9ABC-DEF0-1234-567890ABCDEF"),
                None,
                &adapters
            ),
            Some(20)
        );
        assert_eq!(
            selection.resolve_id(Some("missing-guid"), Some(20), &adapters),
            None
        );
        assert_eq!(selection.resolve_id(None, None, &adapters), Some(10));
        assert_eq!(
            AdapterSelection::Auto.resolve_id(Some("missing-guid"), Some(20), &adapters),
            Some(20)
        );
    }
}
