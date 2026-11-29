//! Startup policy for caches shared by all windows of a data directory.
use crate::{AppSettings, CoreError};

const MIB: u64 = 1024 * 1024;
const COMPACT_THRESHOLD: u64 = 2 * 1024 * MIB;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryProfile {
    Standard,
    Compact,
}

impl MemoryProfile {
    pub(crate) fn startup() -> Result<Self, CoreError> {
        let requested = std::env::var_os("MQTT_EXPLORER_RUST_MEMORY_MODE");
        match requested.as_deref().map(std::ffi::OsStr::to_str) {
            None | Some(Some("auto")) => Ok(Self::automatic(system_capacity())),
            Some(Some("standard")) => Ok(Self::Standard),
            Some(Some("compact")) => Ok(Self::Compact),
            _ => Err(CoreError::InvalidMemoryMode),
        }
    }

    fn automatic(capacity: Option<u64>) -> Self {
        match capacity {
            Some(1..=COMPACT_THRESHOLD) => Self::Compact,
            _ => Self::Standard,
        }
    }

    /// Effective hot payload ceiling in bytes, after applying this machine's cap.
    pub fn hot_bytes(self, settings: &AppSettings) -> u64 {
        match self {
            Self::Standard => settings.hot_bytes,
            Self::Compact => settings
                .hot_bytes
                .min(16 * MIB)
                .max(settings.max_payload_bytes),
        }
    }

    pub(crate) fn metadata_count(self, settings: &AppSettings) -> u64 {
        match self {
            Self::Standard => settings.metadata_count,
            Self::Compact => settings.metadata_count.min(8192),
        }
    }

    pub(crate) fn read_cache_bytes(self, settings: &AppSettings) -> u64 {
        match self {
            Self::Standard => settings.read_cache_bytes,
            Self::Compact => settings.read_cache_bytes.min(4 * MIB),
        }
    }

    pub(crate) fn should_archive(self, pending: usize) -> bool {
        // Tiny (even empty) payloads may never cross the byte watermark. Leave
        // space for bursts and write full transactions well before the entry cap.
        self == Self::Compact && pending >= 2048
    }
}

#[cfg(not(target_os = "linux"))]
fn system_capacity() -> Option<u64> {
    None
}

#[cfg(target_os = "linux")]
fn system_capacity() -> Option<u64> {
    linux::capacity()
}

#[cfg(test)]
#[test]
fn compact_caps_preserve_smaller_user_limits_and_space_for_a_complete_payload() {
    let standard = AppSettings::default();
    let compact = MemoryProfile::Compact;
    assert_eq!(compact.hot_bytes(&standard), standard.max_payload_bytes);
    assert!(compact.metadata_count(&standard) < standard.metadata_count);
    assert!(compact.read_cache_bytes(&standard) < standard.read_cache_bytes);
    let custom = AppSettings {
        hot_bytes: 8192,
        max_payload_bytes: 4096,
        metadata_count: 12,
        read_cache_bytes: 1,
        ..standard
    };
    assert_eq!(compact.hot_bytes(&custom), 8192);
    assert_eq!(compact.metadata_count(&custom), 12);
    assert_eq!(compact.read_cache_bytes(&custom), 1);
    assert_eq!(
        MemoryProfile::automatic(Some(COMPACT_THRESHOLD + 1)),
        MemoryProfile::Standard
    );
}

#[cfg(any(target_os = "linux", test))]
mod linux {
    use std::path::{Component, Path};

    // MemTotal is stable on a Pi even when the kernel uses spare RAM for its
    // filesystem cache. In containers it often describes the entire host.
    fn mem_total(meminfo: &str) -> Option<u64> {
        let mut fields = meminfo
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?
            .split_whitespace();
        let kib = fields.next()?.parse::<u64>().ok()?;
        if fields.next() != Some("kB") || kib == 0 {
            return None;
        }
        kib.checked_mul(1024)
    }

    fn group_limit(root: &Path, relative: &str, file: &str) -> Option<u64> {
        // procfs can expose a membership above the namespace root. Never
        // follow `..` outside the cgroup mount. Check the visible root too.
        let path = Path::new(relative.strip_prefix('/')?);
        let leaf = if path.components().all(|c| matches!(c, Component::Normal(_))) {
            root.join(path)
        } else {
            root.to_path_buf()
        };
        leaf.ancestors()
            .take_while(|dir| dir.starts_with(root))
            .filter_map(|dir| {
                std::fs::read_to_string(dir.join(file))
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| n > 0)
            })
            .min()
    }

    fn effective_capacity(meminfo: &str, membership: &str, root: &Path) -> Option<u64> {
        let groups = membership.lines().filter_map(|line| {
            let mut fields = line.splitn(3, ':');
            let hierarchy = fields.next()?;
            let controllers = fields.next()?;
            let path = fields.next()?;
            if hierarchy == "0" && controllers.is_empty() {
                group_limit(root, path, "memory.max")
            } else if controllers.split(',').any(|name| name == "memory") {
                group_limit(&root.join("memory"), path, "memory.limit_in_bytes")
            } else {
                None
            }
        });
        mem_total(meminfo).into_iter().chain(groups).min()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn capacity() -> Option<u64> {
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let membership = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        effective_capacity(&meminfo, &membership, Path::new("/sys/fs/cgroup"))
    }

    #[cfg(test)]
    #[test]
    fn capacity_uses_the_tightest_visible_limit_and_ignores_temporary_free_memory() {
        use super::MemoryProfile;
        use MemoryProfile::{Compact, Standard};
        use std::fs;
        let root = std::env::temp_dir().join(format!("mqtt-cgroup-{}", uuid::Uuid::new_v4()));
        let child = root.join("slice").join("service");
        fs::create_dir_all(&child).unwrap();
        let host = "MemTotal: 8388608 kB\nMemAvailable: 1024 kB";
        let v2 = "0::/slice/service";
        fs::write(root.join("memory.max"), "max\n").unwrap();
        fs::write(child.join("memory.max"), "max\n").unwrap();
        assert_eq!(
            MemoryProfile::automatic(effective_capacity(host, v2, &root)),
            Standard
        );
        fs::write(root.join("slice/memory.max"), "2147483648\n").unwrap();
        assert_eq!(
            MemoryProfile::automatic(effective_capacity(host, v2, &root)),
            Compact
        );
        fs::write(root.join("memory.max"), "536870912\n").unwrap();
        assert_eq!(effective_capacity(host, v2, &root), Some(536870912));
        assert_eq!(
            effective_capacity("", "0::/../outside", &root),
            Some(536870912)
        );
        fs::create_dir(root.join("memory")).unwrap();
        fs::write(root.join("memory/memory.limit_in_bytes"), "1073741824").unwrap();
        assert_eq!(
            effective_capacity(host, "3:cpu,memory:/", &root),
            Some(1073741824)
        );
        assert_eq!(
            effective_capacity("MemTotal: 524288 kB", "", &root),
            Some(536870912)
        );
        assert_eq!(effective_capacity("MemTotal: 0 kB", "", &root), None);
        assert_eq!(MemoryProfile::automatic(None), Standard);
        fs::remove_dir_all(root).unwrap();
    }
}
