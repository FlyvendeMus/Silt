//! macOS backend: Homebrew, Xcode developer data, ~/Library caches and logs.

mod apps;
mod orphans;
mod packages;
mod targets;

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::apps::InstalledApp;
use crate::config::Config;
use crate::packages::Package;
use crate::platform::{binary_exists, AccessIssue, InfoRow, Platform, SystemProfile};
use crate::targets::CleanupTarget;

pub struct MacOs;

impl Platform for MacOs {
    const NAME: &'static str = "macos";
    const OPEN_COMMAND: &'static str = "open";

    type Details = MacDetails;

    fn detect() -> MacDetails {
        let brew = homebrew_prefix();
        MacDetails {
            has_homebrew: brew.is_some(),
            homebrew_prefix: brew,
            has_xcode: Path::new("/Applications/Xcode.app").is_dir()
                || home_join("Library/Developer/Xcode").is_some_and(|p| p.is_dir()),
            has_macports: binary_exists("port"),
        }
    }

    fn info_rows(d: &MacDetails) -> Vec<InfoRow> {
        vec![
            InfoRow::Text(
                "Package manager",
                if d.has_homebrew { "homebrew" } else { "none" }.into(),
            ),
            InfoRow::Text(
                "Homebrew prefix",
                d.homebrew_prefix
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "—".into()),
            ),
            InfoRow::Gap,
            InfoRow::Flag("Homebrew", d.has_homebrew),
            InfoRow::Flag("Xcode", d.has_xcode),
            InfoRow::Flag("MacPorts", d.has_macports),
        ]
    }

    fn targets(profile: &SystemProfile, _config: &Config) -> Vec<CleanupTarget> {
        let mut t = targets::detect(&profile.details);
        t.extend(orphans::detect());
        t
    }

    fn packages(profile: &SystemProfile) -> (Vec<Package>, Vec<String>) {
        packages::list_installed(&profile.details)
    }

    const HAS_APPS: bool = true;

    fn apps() -> (Vec<InstalledApp>, Vec<String>) {
        apps::list_installed()
    }

    fn quit_app(app: &InstalledApp) -> Option<String> {
        apps::quit_if_running(app)
    }

    fn access_issue() -> Option<AccessIssue> {
        (!has_full_disk_access()).then(|| AccessIssue { app: terminal_app_name() })
    }

    fn open_access_settings() -> std::io::Result<()> {
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }

    /// Relative to `~/Library/Caches`.
    fn known_user_caches() -> &'static [(&'static str, &'static str)] {
        &[
            ("Google/Chrome", "Chrome cache"),
            ("Firefox", "Firefox cache"),
            ("BraveSoftware", "Brave cache"),
            ("Microsoft Edge", "Edge cache"),
            ("pip", "pip cache"),
            ("Yarn", "Yarn cache"),
            ("go-build", "Go build cache"),
            ("CocoaPods", "CocoaPods cache"),
            ("JetBrains", "JetBrains IDE cache"),
            ("ms-playwright", "Playwright browsers"),
            ("node-gyp", "node-gyp headers"),
        ]
    }

    fn skip_user_cache(name: &str) -> bool {
        // Apple's own caches are OS-managed and frequently SIP/TCC-protected.
        // Most are `com.apple.*`; these system daemons use bare names.
        const APPLE: &[&str] = &[
            "AudioUnitCache", "CloudKit", "FamilyCircle", "familycircled", "GameKit",
            "GeoServices", "Maps", "PassKit", "SiriTTS", "askpermissiond", "ssu",
            "TemporaryItems",
        ];
        // Homebrew's has a dedicated `brew cleanup` target.
        name.starts_with("com.apple.") || name == "Homebrew" || APPLE.contains(&name)
    }

    fn leftover_dirs(home: &Path, name: &str) -> Vec<PathBuf> {
        // Conservative: CLI tools from Homebrew mostly follow XDG-ish paths;
        // Application Support is left alone (too easy to hit an unrelated app).
        vec![
            home.join("Library/Caches").join(name),
            home.join("Library/Logs").join(name),
            home.join(".cache").join(name),
        ]
    }

    fn default_scan_excludes() -> Vec<PathBuf> {
        // /System/Volumes holds the Data volume that /Users etc. are firmlinked
        // into — walking both double-counts everything. /Volumes is external
        // and network disks (the /mnt analogue).
        let mut paths: Vec<PathBuf> = [
            "/dev",
            "/Volumes",
            "/System/Volumes",
            "/private/var/vm",
            "/Network",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        // File Provider cloud folders (Nextcloud, Google Drive, OneDrive, …)
        // are not mounts, so mount detection misses them. Walking them is
        // very slow and can force every file to download.
        paths.extend(dirs::home_dir().map(|h| h.join("Library/CloudStorage")));
        paths
    }

    fn protected_paths(home: Option<&Path>) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = [
            "/Applications",
            "/Library",
            "/System",
            "/Users",
            "/Volumes",
            "/bin",
            "/cores",
            "/dev",
            "/etc",
            "/opt",
            "/opt/homebrew",
            "/private",
            "/private/etc",
            "/private/tmp",
            "/private/var",
            "/sbin",
            "/tmp",
            "/usr",
            "/usr/local",
            "/var",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        if let Some(home) = home {
            paths.push(home.to_path_buf());
            paths.push(home.join("Library"));
        }
        paths
    }

    fn hide_mount(mount_point: &Path, fs_type: &str) -> bool {
        if matches!(fs_type, "devfs" | "autofs" | "nullfs") {
            return true;
        }
        // APFS system-container helper volumes. The Data volume stays: it's
        // where user data actually lives.
        const INTERNAL: &[&str] = &["VM", "Preboot", "Update", "xarts", "iSCPreboot", "Hardware"];
        mount_point
            .strip_prefix("/System/Volumes")
            .ok()
            .and_then(|rest| rest.to_str())
            .is_some_and(|rest| INTERNAL.contains(&rest))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MacDetails {
    pub has_homebrew: bool,
    pub homebrew_prefix: Option<PathBuf>,
    pub has_xcode: bool,
    pub has_macports: bool,
}

/// Homebrew's prefix without running `brew` (it's a Ruby program and takes
/// ~0.5 s to answer `brew --prefix`).
fn homebrew_prefix() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HOMEBREW_PREFIX") {
        let p = PathBuf::from(p);
        if p.join("bin/brew").is_file() {
            return Some(p);
        }
    }
    ["/opt/homebrew", "/usr/local"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.join("bin/brew").is_file())
}

fn home_join(rel: &str) -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(rel))
}

/// Probe TCC-protected locations. A permission error means Full Disk Access
/// is off for the host terminal; missing paths prove nothing, so they're
/// skipped. With no verdict we assume access (no false alarms).
fn has_full_disk_access() -> bool {
    use std::io::ErrorKind::PermissionDenied;
    let tcc = Path::new("/Library/Application Support/com.apple.TCC/TCC.db");
    if let Err(e) = std::fs::File::open(tcc) {
        if e.kind() == PermissionDenied {
            return false;
        }
    }
    if let Some(safari) = home_join("Library/Safari") {
        if let Err(e) = std::fs::read_dir(safari) {
            if e.kind() == PermissionDenied {
                return false;
            }
        }
    }
    true
}

/// Friendly name of the terminal hosting Silt, for the permission guide.
fn terminal_app_name() -> String {
    match std::env::var("TERM_PROGRAM").as_deref() {
        Ok("Apple_Terminal") => "Terminal",
        Ok("iTerm.app") => "iTerm",
        Ok("ghostty") => "Ghostty",
        Ok("WezTerm") => "WezTerm",
        Ok("vscode") => "Visual Studio Code",
        Ok("Hyper") => "Hyper",
        Ok("WarpTerminal") => "Warp",
        Ok("kitty") => "kitty",
        Ok("Alacritty") => "Alacritty",
        _ => "your terminal app",
    }
    .into()
}
