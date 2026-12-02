//! Installed-application model for the Apps tab. Backends that support it
//! (currently macOS) build `InstalledApp`s with their bundle plus every
//! leftover file they could attribute to it; a deep uninstall removes all of
//! them through the same confirm + sudo-gate flow as every other deletion.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// A file or directory an app left outside its bundle (preferences, caches,
/// containers, launch agents, …).
#[derive(Debug, Clone)]
pub struct Leftover {
    pub path: PathBuf,
    pub size: u64,
    /// Why this can't be removed right now (e.g. macOS app-data protection
    /// without Full Disk Access). Blocked leftovers are shown but skipped.
    pub blocked: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct InstalledApp {
    /// Unique key: the bundle path.
    pub id: String,
    pub name: String,
    pub bundle_id: Option<String>,
    pub version: String,
    /// The `.app` bundle itself.
    pub path: PathBuf,
    pub app_size: u64,
    /// Everything else a deep uninstall removes.
    pub leftovers: Vec<Leftover>,
    /// Unix seconds of the last launch, when the OS knows it.
    pub last_used: Option<u64>,
    /// Why Silt refuses to remove this app (OS-owned), if it does.
    pub protected: Option<&'static str>,
    /// True when any path to remove belongs to another user (needs sudo).
    pub needs_root: bool,
}

impl InstalledApp {
    /// Bytes of the leftovers a deep uninstall can actually remove.
    pub fn leftover_size(&self) -> u64 {
        self.removable_leftovers().map(|l| l.size).sum()
    }

    pub fn removable_leftovers(&self) -> impl Iterator<Item = &Leftover> {
        self.leftovers.iter().filter(|l| l.blocked.is_none())
    }

    pub fn blocked_leftovers(&self) -> impl Iterator<Item = &Leftover> {
        self.leftovers.iter().filter(|l| l.blocked.is_some())
    }

    /// Bundle + leftovers: what a deep uninstall frees.
    pub fn total_size(&self) -> u64 {
        self.app_size + self.leftover_size()
    }
}

/// Sort order for the Apps tab. `s` cycles through these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSort {
    /// Biggest total footprint (bundle + leftovers) first.
    Size,
    /// Longest since last launch first; never-seen-launched at the top.
    LeastUsed,
    Name,
}

impl AppSort {
    pub fn next(self) -> AppSort {
        match self {
            AppSort::Size => AppSort::LeastUsed,
            AppSort::LeastUsed => AppSort::Name,
            AppSort::Name => AppSort::Size,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AppSort::Size => "size",
            AppSort::LeastUsed => "least used",
            AppSort::Name => "name",
        }
    }
}

/// Enumerate installed apps on platforms that support the Apps tab.
pub fn list_installed() -> (Vec<InstalledApp>, Vec<String>) {
    crate::platform::apps()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Compact "how long ago" label: `today`, `3d ago`, `5w ago`, `8mo ago`, `2y ago`.
pub fn ago(last_used: Option<u64>) -> String {
    ago_from(last_used, now_secs())
}

fn ago_from(last_used: Option<u64>, now: u64) -> String {
    let Some(t) = last_used else {
        return "unknown".into();
    };
    let days = now.saturating_sub(t) / 86_400;
    match days {
        0 => "today".into(),
        1..=13 => format!("{days}d ago"),
        14..=59 => format!("{}w ago", days / 7),
        60..=729 => format!("{}mo ago", days / 30),
        _ => format!("{}y ago", days / 365),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_labels() {
        let now = 1_000 * 86_400;
        assert_eq!(ago_from(None, now), "unknown");
        assert_eq!(ago_from(Some(now - 3600), now), "today");
        assert_eq!(ago_from(Some(now - 3 * 86_400), now), "3d ago");
        assert_eq!(ago_from(Some(now - 21 * 86_400), now), "3w ago");
        assert_eq!(ago_from(Some(now - 240 * 86_400), now), "8mo ago");
        assert_eq!(ago_from(Some(now - 800 * 86_400), now), "2y ago");
    }

    #[test]
    fn sort_cycles() {
        assert_eq!(AppSort::Size.next(), AppSort::LeastUsed);
        assert_eq!(AppSort::LeastUsed.next(), AppSort::Name);
        assert_eq!(AppSort::Name.next(), AppSort::Size);
    }
}
