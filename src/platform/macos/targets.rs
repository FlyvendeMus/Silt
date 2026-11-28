//! macOS cleanup targets: Homebrew, Xcode/simulator data, logs, crash
//! reports, trash.

use std::path::{Path, PathBuf};

use super::MacDetails;
use crate::platform::{binary_exists, dir_has_entries};
use crate::targets::{Category, CleanupAction, CleanupTarget, RiskTier};

pub fn detect(d: &MacDetails) -> Vec<CleanupTarget> {
    let mut targets = Vec::new();
    if let Some(prefix) = &d.homebrew_prefix {
        targets.extend(homebrew(prefix));
    }
    if let Some(home) = dirs::home_dir() {
        targets.extend(xcode(&home));
        targets.extend(logs_and_trash(&home));
    }
    targets.extend(system_crash_data());
    targets
}

fn homebrew(prefix: &Path) -> Vec<CleanupTarget> {
    let brew = prefix.join("bin/brew").display().to_string();
    let cache = std::env::var_os("HOMEBREW_CACHE")
        .map(PathBuf::from)
        .or_else(|| dirs::cache_dir().map(|c| c.join("Homebrew")));

    vec![
        CleanupTarget {
            id: "brew-cleanup".into(),
            label: "Homebrew cache & old versions".into(),
            category: Category::PackageManager,
            risk: RiskTier::Safe,
            paths: cache.into_iter().filter(|p| p.is_dir()).collect(),
            size_bytes: None,
            action: CleanupAction::RunCommand {
                cmd: brew.clone(),
                args: vec!["cleanup".into(), "--prune=all".into()],
                needs_root: false,
            },
            description:
                "Remove downloads and outdated formula versions (brew cleanup --prune=all)".into(),
        },
        CleanupTarget {
            id: "brew-autoremove".into(),
            label: "Unneeded Homebrew dependencies".into(),
            category: Category::PackageManager,
            risk: RiskTier::Moderate,
            paths: Vec::new(),
            size_bytes: None,
            action: CleanupAction::RunCommand {
                cmd: brew,
                args: vec!["autoremove".into()],
                needs_root: false,
            },
            description:
                "Uninstall formulae that were only installed as dependencies (brew autoremove)"
                    .into(),
        },
    ]
}

fn xcode(home: &Path) -> Vec<CleanupTarget> {
    let dev = home.join("Library/Developer");
    let mut targets = Vec::new();

    let contents = |id: &str, label: &str, rel: &str, risk: RiskTier, desc: &str| {
        let path = dev.join(rel);
        dir_has_entries(&path).then(|| CleanupTarget {
            id: id.into(),
            label: label.into(),
            category: Category::UserCache,
            risk,
            paths: vec![path.clone()],
            size_bytes: None,
            action: CleanupAction::DeletePathContents(vec![path]),
            description: desc.into(),
        })
    };

    targets.extend(contents(
        "xcode-derived-data",
        "Xcode DerivedData",
        "Xcode/DerivedData",
        RiskTier::Safe,
        "Delete Xcode build intermediates and indexes (rebuilt on next build)",
    ));
    targets.extend(contents(
        "simulator-caches",
        "Simulator caches",
        "CoreSimulator/Caches",
        RiskTier::Safe,
        "Delete iOS Simulator dyld and runtime caches",
    ));
    for (id, label, rel) in [
        (
            "xcode-ios-device-support",
            "iOS DeviceSupport",
            "Xcode/iOS DeviceSupport",
        ),
        (
            "xcode-watchos-device-support",
            "watchOS DeviceSupport",
            "Xcode/watchOS DeviceSupport",
        ),
    ] {
        targets.extend(contents(
            id,
            label,
            rel,
            RiskTier::Moderate,
            "Delete debug symbols for connected devices (re-copied when a device reconnects)",
        ));
    }
    targets.extend(contents(
        "xcode-archives",
        "Xcode Archives",
        "Xcode/Archives",
        RiskTier::Caution,
        "Delete archived app builds — including the dSYMs needed to symbolicate \
         crash reports for shipped versions",
    ));

    if binary_exists("xcrun") && dir_has_entries(&dev.join("CoreSimulator/Devices")) {
        targets.push(CleanupTarget {
            id: "simulators-unavailable".into(),
            label: "Unavailable simulators".into(),
            category: Category::UserCache,
            risk: RiskTier::Moderate,
            paths: Vec::new(),
            size_bytes: None,
            action: CleanupAction::RunCommand {
                cmd: "xcrun".into(),
                args: vec!["simctl".into(), "delete".into(), "unavailable".into()],
                needs_root: false,
            },
            description: "Delete simulators whose runtime is no longer installed".into(),
        });
    }
    targets
}

fn logs_and_trash(home: &Path) -> Vec<CleanupTarget> {
    let mut targets = Vec::new();
    let logs = home.join("Library/Logs");
    if dir_has_entries(&logs) {
        targets.push(CleanupTarget {
            id: "user-logs".into(),
            label: "User logs & crash reports".into(),
            category: Category::SystemLogs,
            risk: RiskTier::Moderate,
            paths: vec![logs.clone()],
            size_bytes: None,
            action: CleanupAction::DeletePathContents(vec![logs]),
            description: "Delete app logs and diagnostic reports in ~/Library/Logs".into(),
        });
    }
    // Reading ~/.Trash needs Full Disk Access for the terminal. Without it we
    // can't size or list the contents, so fall back to asking Finder to empty
    // the Trash (Finder has the access; macOS may prompt for Automation once).
    let trash = home.join(".Trash");
    if trash.is_dir() && std::fs::read_dir(&trash).is_err() {
        targets.push(CleanupTarget {
            id: "trash".into(),
            label: "Trash (size unknown: no Full Disk Access)".into(),
            category: Category::Trash,
            risk: RiskTier::Moderate,
            paths: vec![],
            size_bytes: None,
            action: CleanupAction::RunCommand {
                cmd: "osascript".into(),
                args: vec![
                    "-e".into(),
                    "tell application \"Finder\" to empty trash".into(),
                ],
                needs_root: false,
            },
            description: "Empty the Trash via Finder (grant your terminal Full Disk Access to see its size)".into(),
        });
    } else if dir_has_entries(&trash) {
        targets.push(CleanupTarget {
            id: "trash".into(),
            label: "Trash".into(),
            category: Category::Trash,
            risk: RiskTier::Moderate,
            paths: vec![trash.clone()],
            size_bytes: None,
            action: CleanupAction::DeletePathContents(vec![trash]),
            description: "Empty the Trash (~/.Trash)".into(),
        });
    }
    targets
}

fn system_crash_data() -> Vec<CleanupTarget> {
    let mut targets = Vec::new();
    for (id, dir, label) in [
        (
            "crash-reports-system",
            "/Library/Logs/DiagnosticReports",
            "System crash reports",
        ),
        ("coredumps", "/cores", "Core dumps (/cores)"),
    ] {
        let path = PathBuf::from(dir);
        if dir_has_entries(&path) {
            targets.push(CleanupTarget {
                id: id.into(),
                label: label.into(),
                category: Category::SystemLogs,
                risk: RiskTier::Moderate,
                paths: vec![path.clone()],
                size_bytes: None,
                action: CleanupAction::DeletePathContents(vec![path]),
                description: format!("Delete crash data in {dir}"),
            });
        }
    }
    targets
}
