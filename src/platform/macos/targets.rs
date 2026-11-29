//! macOS cleanup targets: Homebrew, Xcode/simulator data, logs, crash
//! reports, trash.

use std::path::{Path, PathBuf};

use super::MacDetails;
use crate::platform::{binary_exists, dir_has_entries, run_capture};
use crate::targets::{Category, CleanupAction, CleanupTarget, RiskTier};

pub fn detect(d: &MacDetails) -> Vec<CleanupTarget> {
    let mut targets = Vec::new();
    if let Some(prefix) = &d.homebrew_prefix {
        targets.extend(homebrew(prefix));
    }
    if let Some(home) = dirs::home_dir() {
        targets.extend(xcode(&home));
        targets.extend(logs_and_trash(&home));
        targets.extend(dev_and_app_data(&home));
        targets.extend(stale_installers(&home));
        targets.extend(backups_and_mail(&home));
    }
    targets.extend(system_crash_data());
    targets.extend(system_leftovers());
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

fn contents_target(
    id: &str,
    label: &str,
    category: Category,
    path: PathBuf,
    risk: RiskTier,
    desc: &str,
) -> Option<CleanupTarget> {
    dir_has_entries(&path).then(|| CleanupTarget {
        id: id.into(),
        label: label.into(),
        category,
        risk,
        action: CleanupAction::DeletePathContents(vec![path.clone()]),
        paths: vec![path],
        size_bytes: None,
        description: desc.into(),
    })
}

/// Subfolders Chromium/Electron apps use purely as disposable caches.
const WEB_CACHE_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "GrShaderCache",
    "ShaderCache",
    "CachedData",
    "CachedExtensionVSIXs",
    "Service Worker/CacheStorage",
];

fn dev_and_app_data(home: &Path) -> Vec<CleanupTarget> {
    let lib = home.join("Library");
    let mut t = Vec::new();
    let mut add = |x: Option<CleanupTarget>| t.extend(x);

    for (id, label, rel, risk, desc) in [
        (
            "android-sdk-system-images",
            "Android emulator system images",
            "Android/sdk/system-images",
            RiskTier::Moderate,
            "Delete emulator OS images (re-download from the SDK Manager)",
        ),
        (
            "android-sdk-ndk",
            "Android NDK",
            "Android/sdk/ndk",
            RiskTier::Moderate,
            "Delete installed NDK versions (re-download from the SDK Manager)",
        ),
        (
            "android-sdk-sources",
            "Android SDK sources",
            "Android/sdk/sources",
            RiskTier::Safe,
            "Delete platform source archives used only for browsing in the IDE",
        ),
        (
            "unity-cache",
            "Unity asset cache",
            "Unity/cache",
            RiskTier::Safe,
            "Delete Unity Hub's package and asset caches (re-downloaded when needed)",
        ),
        (
            "screen-recordings",
            "Screen recordings",
            "ScreenRecordings",
            RiskTier::Caution,
            "Delete recordings saved in ~/Library/ScreenRecordings — these are your files",
        ),
        (
            "claude-vm-bundles",
            "Claude desktop VM images",
            "Application Support/Claude/vm_bundles",
            RiskTier::Moderate,
            "Delete the Claude desktop app's virtual machine images (re-downloaded on use)",
        ),
    ] {
        let cat = if id == "screen-recordings" { Category::UserCache } else { Category::DevTools };
        add(contents_target(id, label, cat, lib.join(rel), risk, desc));
    }

    // Per-app web caches under Application Support (Electron, Chromium forks).
    let mut web_caches = Vec::new();
    if let Ok(rd) = std::fs::read_dir(lib.join("Application Support")) {
        for app in rd.flatten() {
            if app.file_name().to_string_lossy().starts_with("com.apple.") {
                continue;
            }
            for sub in WEB_CACHE_DIRS {
                let p = app.path().join(sub);
                if dir_has_entries(&p) {
                    web_caches.push(p);
                }
            }
        }
    }
    if !web_caches.is_empty() {
        t.push(CleanupTarget {
            id: "app-web-caches".into(),
            label: format!("Electron & browser-engine caches ({})", web_caches.len()),
            category: Category::UserCache,
            risk: RiskTier::Safe,
            paths: web_caches.clone(),
            size_bytes: None,
            action: CleanupAction::DeletePathContents(web_caches),
            description: "Delete Cache, GPUCache and code caches of apps like VS Code, Slack, \
                          Discord and Claude (rebuilt on next launch; quit them first)"
                .into(),
        });
    }
    t
}

/// Installers in ~/Downloads that have sat there for a week.
fn stale_installers(home: &Path) -> Vec<CleanupTarget> {
    let week = std::time::Duration::from_secs(7 * 86_400);
    let Ok(rd) = std::fs::read_dir(home.join("Downloads")) else {
        return Vec::new();
    };
    let files: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            [".dmg", ".pkg", ".iso", ".xip"].iter().any(|x| name.ends_with(x))
        })
        .filter(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > week)
        })
        .map(|e| e.path())
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    vec![CleanupTarget {
        id: "stale-installers".into(),
        label: format!("Old installers in ~/Downloads ({})", files.len()),
        category: Category::UserCache,
        risk: RiskTier::Moderate,
        paths: files.clone(),
        size_bytes: None,
        action: CleanupAction::DeletePaths(files),
        description: "Delete .dmg, .pkg, .iso and .xip files older than 7 days".into(),
    }]
}

fn backups_and_mail(home: &Path) -> Vec<CleanupTarget> {
    let mut t = Vec::new();
    // Both sit behind Full Disk Access; `dir_has_entries` is false without it.
    t.extend(contents_target(
        "ios-backups",
        "iPhone & iPad backups",
        Category::UserCache,
        home.join("Library/Application Support/MobileSync/Backup"),
        RiskTier::Caution,
        "Delete local device backups made by Finder — they may be your only copy",
    ));
    t.extend(contents_target(
        "mail-downloads",
        "Mail attachment downloads",
        Category::UserCache,
        home.join("Library/Containers/com.apple.mail/Data/Library/Mail Downloads"),
        RiskTier::Moderate,
        "Delete attachments Mail opened (the originals stay on the mail server)",
    ));
    t
}

fn system_leftovers() -> Vec<CleanupTarget> {
    let mut t = Vec::new();
    t.extend(contents_target(
        "software-update-downloads",
        "Downloaded macOS updates",
        Category::SystemLogs,
        PathBuf::from("/Library/Updates"),
        RiskTier::Moderate,
        "Delete staged software update files in /Library/Updates",
    ));
    // Local Time Machine snapshots hold deleted files hostage until thinned.
    let has_snapshots = binary_exists("tmutil")
        && run_capture("tmutil", &["listlocalsnapshots", "/"])
            .is_some_and(|o| o.lines().any(|l| l.contains("com.apple.TimeMachine.")));
    if has_snapshots {
        t.push(CleanupTarget {
            id: "tm-local-snapshots".into(),
            label: "Time Machine local snapshots".into(),
            category: Category::SystemLogs,
            risk: RiskTier::Moderate,
            paths: Vec::new(),
            size_bytes: None,
            action: CleanupAction::RunCommand {
                cmd: "tmutil".into(),
                args: vec![
                    "thinlocalsnapshots".into(),
                    "/".into(),
                    "9999999999".into(),
                    "4".into(),
                ],
                needs_root: true,
            },
            description: "Thin local snapshots on this disk (backups on your Time Machine drive are untouched)"
                .into(),
        });
    }
    t
}
