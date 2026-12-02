//! Application inventory for the Apps tab: `.app` bundles in /Applications
//! and ~/Applications, plus the files each one scatters across `~/Library`
//! and `/Library` (preferences, caches, containers, launch agents, …).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::apps::{InstalledApp, Leftover};
use crate::platform::{path_needs_root, run_capture};
use crate::scanner::walker::path_size;

/// How a search directory's entries are matched against an app.
#[derive(Clone, Copy)]
pub(super) struct SearchDir {
    pub(super) rel: &'static str,
    /// Also match an entry named exactly like the app ("Application
    /// Support/Discord"). Only where vendors actually do that.
    pub(super) by_name: bool,
    /// App-group containers: `TEAMID.com.vendor.app`, `group.com.vendor.app`.
    pub(super) group: bool,
}

const fn d(rel: &'static str, by_name: bool, group: bool) -> SearchDir {
    SearchDir { rel, by_name, group }
}

/// Relative to `~/Library`.
pub(super) const USER_DIRS: &[SearchDir] = &[
    d("Application Support", true, false),
    d("Application Scripts", false, false),
    d("Caches", true, false),
    d("Containers", false, false),
    d("Group Containers", false, true),
    d("Cookies", false, false),
    d("HTTPStorages", false, false),
    d("LaunchAgents", false, false),
    d("Logs", true, false),
    d("Preferences", false, false),
    d("Preferences/ByHost", false, false),
    d("Saved Application State", false, false),
    d("WebKit", false, false),
];

/// Relative to `/Library` (machine-wide; usually root-owned).
pub(super) const SYSTEM_DIRS: &[SearchDir] = &[
    d("Application Support", true, false),
    d("Caches", false, false),
    d("LaunchAgents", false, false),
    d("LaunchDaemons", false, false),
    d("Logs", true, false),
    d("Preferences", false, false),
    d("PrivilegedHelperTools", false, false),
];

/// File suffixes stripped before comparing an entry to a bundle id.
pub(super) const SUFFIXES: &[&str] = &[".plist", ".savedState", ".binarycookies"];

pub fn list_installed() -> (Vec<InstalledApp>, Vec<String>) {
    let mut warnings = Vec::new();
    let home = dirs::home_dir();

    let mut bundles = Vec::new();
    for (root, max) in app_roots(home.as_deref()) {
        find_bundles(&root, 0, max, &mut bundles);
    }
    let opaque = opaque_app_folders(&bundles);
    bundles.extend(opaque);
    bundles.sort();
    bundles.dedup();
    if bundles.is_empty() {
        warnings.push("no applications found in /Applications or ~/Applications".into());
        return (Vec::new(), warnings);
    }

    let last_used = spotlight_last_used(&bundles);
    if last_used.is_none() {
        warnings.push(
            "Spotlight dates unavailable — last-used falls back to file access times".into(),
        );
    }

    let mut apps: Vec<InstalledApp> = bundles
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let info = read_info_plist(path);
            let str_key = |k: &str| info.get(k).and_then(Value::as_str).map(str::to_string);
            let name = str_key("CFBundleDisplayName")
                .or_else(|| str_key("CFBundleName"))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| bundle_stem(path));
            let bundle_id = str_key("CFBundleIdentifier").filter(|id| valid_bundle_id(id));
            let version = str_key("CFBundleShortVersionString")
                .or_else(|| str_key("CFBundleVersion"))
                .unwrap_or_default();
            let exec = str_key("CFBundleExecutable");
            let used = last_used
                .as_ref()
                .and_then(|v| v.get(i).copied().flatten())
                .or_else(|| exec_atime(path, exec.as_deref()));
            let protected = protection(path, bundle_id.as_deref());
            InstalledApp {
                id: path.display().to_string(),
                name,
                bundle_id,
                version,
                path: path.clone(),
                app_size: 0,
                leftovers: Vec::new(),
                last_used: used,
                protected,
                needs_root: false,
            }
        })
        .collect();

    attach_leftovers(&mut apps, home.as_deref());

    if !has_full_disk_access() {
        let mut blocked = 0;
        for l in apps.iter_mut().flat_map(|a| a.leftovers.iter_mut()) {
            if is_protected_container(&l.path, home.as_deref()) {
                l.blocked = Some(NEEDS_FDA);
                blocked += 1;
            }
        }
        if blocked > 0 {
            warnings.push(format!(
                "{blocked} app container(s) can't be removed without Full Disk Access — \
                 grant it to your terminal in System Settings › Privacy & Security, then restart Silt"
            ));
        }
    }

    for app in &mut apps {
        app.app_size = path_size(&app.path);
        for l in &mut app.leftovers {
            l.size = path_size(&l.path);
        }
        app.needs_root = path_needs_root(&app.path)
            || app.removable_leftovers().any(|l| path_needs_root(&l.path));
    }
    (apps, warnings)
}

/// Collect `.app` bundles under `dir`, descending into plain folders (vendor
/// suites like "Adobe Photoshop 2026/") but never into a bundle.
pub(super) fn find_bundles(dir: &Path, depth: usize, max: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let Ok(meta) = p.symlink_metadata() else { continue };
        if meta.file_type().is_symlink() {
            // A linked app (`ln -s ~/Games/X.app /Applications`): the real
            // bundle is what holds the bytes, so list that instead.
            if p.extension().is_some_and(|e| e == "app") {
                if let Ok(real) = p.canonicalize() {
                    if real.is_dir() && !real.starts_with("/System") {
                        out.push(real);
                    }
                }
            }
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        if p.extension().is_some_and(|e| e == "app") || is_bundle_dir(&p) {
            out.push(p);
        } else if depth < max {
            find_bundles(&p, depth + 1, max, out);
        }
    }
}

/// An application bundle that lacks the `.app` extension (some vendors ship
/// `/Applications/Name/Contents/Info.plist` with a plain folder name).
fn is_bundle_dir(p: &Path) -> bool {
    p.join("Contents/Info.plist").is_file() && p.join("Contents/MacOS").is_dir()
}

/// Where applications live, with how many folder levels to descend. Vendor
/// suites nest (`Adobe Photoshop 2026/…app`); games and casks sit deeper.
pub(super) fn app_roots(home: Option<&Path>) -> Vec<(PathBuf, usize)> {
    let mut roots = vec![(PathBuf::from("/Applications"), 2)];
    if let Some(h) = home {
        roots.push((h.join("Applications"), 2));
        // Loose downloads people run straight from where they landed.
        for loose in ["Downloads", "Desktop", "Documents"] {
            roots.push((h.join(loose), 0));
        }
        // Launchers that install games as bundles under Application Support.
        for rel in [
            "Library/Application Support/Steam/steamapps/common",
            "Library/Application Support/Battle.net/Versions",
            "Library/Application Support/Epic/EpicGamesLauncher/Data/Games",
            "Library/Application Support/Sandbox Interactive GmbH/Albion Online Launcher/game",
        ] {
            roots.push((h.join(rel), 2));
        }
    }
    // Epic Games installs for every user of the machine.
    roots.push((PathBuf::from("/Users/Shared/Epic Games"), 2));
    // Casks whose app was never moved into /Applications live in the Caskroom.
    for prefix in ["/opt/homebrew", "/usr/local"] {
        roots.push((Path::new(prefix).join("Caskroom"), 2));
    }
    roots
}

fn bundle_stem(path: &Path) -> String {
    let name = if path.extension().is_some_and(|e| e == "app") {
        path.file_stem()
    } else {
        path.file_name()
    };
    name.map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Top-level `/Applications` folders that hold an app but no bundle (games,
/// Java/Unix-style installs like `/Applications/Factorio`). Listed as one app
/// each so their size and `~/Library` leftovers are visible and removable.
fn opaque_app_folders(bundles: &[PathBuf]) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir("/Applications") else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let is_plain_dir = p.symlink_metadata().is_ok_and(|m| m.is_dir());
            let skip = name.starts_with('.')
                || name == "Utilities"
                || name.ends_with(".localized")
                || p.extension().is_some_and(|x| x == "app");
            let holds_bundle = bundles.iter().any(|b| b.starts_with(&p));
            (is_plain_dir && !skip && !holds_bundle).then_some(p)
        })
        .collect()
}

/// `Contents/Info.plist` as JSON (handles binary plists via `plutil`).
fn read_info_plist(app: &Path) -> serde_json::Map<String, Value> {
    let plist = app.join("Contents/Info.plist");
    run_capture(
        "plutil",
        &["-convert", "json", "-o", "-", &plist.to_string_lossy()],
    )
    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    .and_then(|v| v.as_object().cloned())
    .unwrap_or_default()
}

/// `CFBundleIdentifier` of a bundle on disk, lowercased.
pub(super) fn bundle_id_of(app: &Path) -> Option<String> {
    read_info_plist(app)
        .get("CFBundleIdentifier")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
}

/// Reverse-DNS ids only. Bundle ids are also interpolated into AppleScript
/// when quitting an app, so nothing but `[A-Za-z0-9.-_]` gets through.
pub fn valid_bundle_id(id: &str) -> bool {
    id.contains('.')
        && id.len() >= 5
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn protection(path: &Path, bundle_id: Option<&str>) -> Option<&'static str> {
    if path.starts_with("/System") {
        return Some("part of macOS");
    }
    if bundle_id.is_some_and(|id| id.to_ascii_lowercase().starts_with("com.apple.")) {
        return Some("Apple app protected by macOS");
    }
    None
}

/// Last-used dates for every bundle from one batched `mdls` call. `None`
/// when Spotlight is unavailable or the output doesn't line up.
fn spotlight_last_used(bundles: &[PathBuf]) -> Option<Vec<Option<u64>>> {
    let mut args: Vec<String> = vec!["-name".into(), "kMDItemLastUsedDate".into(), "-raw".into()];
    args.extend(bundles.iter().map(|b| b.to_string_lossy().into_owned()));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_capture("mdls", &refs)?;
    let vals: Vec<Option<u64>> = out
        .split('\0')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(parse_mdls_date)
        .collect();
    (vals.len() == bundles.len()).then_some(vals)
}

/// `2026-11-28 11:07:13 +0000` → Unix seconds. `(null)` → None.
fn parse_mdls_date(s: &str) -> Option<u64> {
    let mut parts = s.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let offset = parts.next().unwrap_or("+0000");
    let mut ymd = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (ymd.next()??, ymd.next()??, ymd.next()??);
    let mut hms = time.split(':').map(|x| x.parse::<i64>().ok());
    let (hh, mm, ss) = (hms.next()??, hms.next()??, hms.next()??);
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let off_digits = offset.trim_start_matches(['+', '-']);
    let off_h: i64 = off_digits.get(0..2)?.parse().ok()?;
    let off_m: i64 = off_digits.get(2..4)?.parse().ok()?;
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss - sign * (off_h * 3600 + off_m * 60);
    u64::try_from(secs).ok()
}

/// Fallback last-used: access time of the main executable.
fn exec_atime(app: &Path, exec: Option<&str>) -> Option<u64> {
    let exec = exec.map(str::to_string).unwrap_or_else(|| bundle_stem(app));
    std::fs::metadata(app.join("Contents/MacOS").join(exec))
        .and_then(|m| m.accessed())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// Find each app's leftovers. Entries claimed by a more specific installed
/// app (Chrome Canary's `com.google.Chrome.canary` vs Chrome's
/// `com.google.Chrome`) go to that app only.
fn attach_leftovers(apps: &mut [InstalledApp], home: Option<&Path>) {
    let mut dirs: Vec<(PathBuf, SearchDir)> = Vec::new();
    if let Some(h) = home {
        let lib = h.join("Library");
        dirs.extend(USER_DIRS.iter().map(|s| (lib.join(s.rel), *s)));
    }
    let sys = PathBuf::from("/Library");
    dirs.extend(SYSTEM_DIRS.iter().map(|s| (sys.join(s.rel), *s)));

    // List each search dir once.
    let listings: Vec<(SearchDir, Vec<(String, PathBuf)>)> = dirs
        .into_iter()
        .map(|(dir, spec)| {
            let entries = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                        .collect()
                })
                .unwrap_or_default();
            (spec, entries)
        })
        .collect();

    let ids: Vec<Option<String>> = apps
        .iter()
        .map(|a| a.bundle_id.as_ref().map(|s| s.to_ascii_lowercase()))
        .collect();
    let flat_names: Vec<String> = apps.iter().map(|a| flatten(&a.name)).collect();
    // Rank: exact id/name matches beat name-suffix matches; among those the
    // longest matching bundle id wins.
    let mut claimed: HashMap<PathBuf, (usize, usize)> = HashMap::new();
    for (i, app) in apps.iter().enumerate() {
        if app.protected.is_some() {
            continue;
        }
        for (spec, entries) in &listings {
            for (name, path) in entries {
                let rank = if entry_matches(name, ids[i].as_deref(), &app.name, *spec) {
                    1000 + ids[i].as_ref().map_or(0, String::len)
                } else if flat_name_matches(name, &flat_names[i]) {
                    1
                } else {
                    continue;
                };
                if claimed.get(path).is_none_or(|&(_, r)| rank > r) {
                    claimed.insert(path.clone(), (i, rank));
                }
            }
        }
    }
    let mut paths: Vec<(PathBuf, usize)> = claimed.into_iter().map(|(p, (i, _))| (p, i)).collect();
    paths.sort();
    for (path, i) in paths {
        if safe_leftover(&path) {
            apps[i].leftovers.push(Leftover { path, size: 0, blocked: None });
        }
    }
}

/// Does a search-dir entry belong to this app? `id` is lowercased.
fn entry_matches(entry: &str, id: Option<&str>, app_name: &str, spec: SearchDir) -> bool {
    let mut stem = entry;
    for suf in SUFFIXES {
        if let Some(s) = stem.strip_suffix(suf) {
            stem = s;
            break;
        }
    }
    let stem_lc = stem.to_ascii_lowercase();
    if let Some(id) = id {
        if stem_lc == id {
            return true;
        }
        // `com.vendor.app.helper`, ByHost `com.vendor.app.<UUID>`. Two-part
        // ids (`com.vendor`) are too broad to prefix-match.
        if id.matches('.').count() >= 2 && stem_lc.starts_with(&format!("{id}.")) {
            return true;
        }
        if spec.group
            && (stem_lc.ends_with(&format!(".{id}")) || stem_lc.contains(&format!(".{id}.")))
        {
            return true;
        }
    }
    spec.by_name && app_name.chars().count() >= 3 && stem.eq_ignore_ascii_case(app_name)
}

/// Lowercase letters and digits only.
fn flatten(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// Id-style entries named after the app but not its bundle id, e.g. a game
/// whose Info.plist id differs from its data folder
/// (`com.MassiveMonster.CultOfTheLamb` for "Cult of the Lamb"). The entry must
/// look like a reverse-DNS name ending in the app name; long names only.
fn flat_name_matches(entry: &str, flat_app: &str) -> bool {
    if flat_app.len() < 8 {
        return false;
    }
    let mut stem = entry;
    for suf in SUFFIXES {
        if let Some(s) = stem.strip_suffix(suf) {
            stem = s;
            break;
        }
    }
    let lc = stem.to_ascii_lowercase();
    if lc.starts_with("com.apple.") || lc.matches('.').count() < 2 {
        return false;
    }
    flatten(&lc).ends_with(flat_app)
}

/// Last line of defence: only direct children of a known Library folder,
/// never a protected system path.
pub(super) fn safe_leftover(path: &Path) -> bool {
    let protected = crate::platform::protected_paths();
    if protected.iter().any(|p| p == path) {
        return false;
    }
    let Some(parent) = path.parent() else { return false };
    let parent_ok = |base: &Path, list: &[SearchDir]| list.iter().any(|s| parent == base.join(s.rel));
    parent_ok(Path::new("/Library"), SYSTEM_DIRS)
        || dirs::home_dir().is_some_and(|h| parent_ok(&h.join("Library"), USER_DIRS))
}

/// Stop a running app before its bundle is deleted: SIGTERM, then SIGKILL
/// if it hasn't exited after a few seconds. Signals instead of an AppleScript
/// `quit` because that can block indefinitely on an Automation permission
/// prompt or a "save changes?" sheet. Bounded to ~4 s.
pub fn quit_if_running(app: &InstalledApp) -> Option<String> {
    let exec_prefix = format!("{}/", app.path.join("Contents/MacOS").display());
    let pids = || -> Vec<i32> {
        run_capture("ps", &["-axo", "pid=,command="])
            .map(|out| {
                out.lines()
                    .filter_map(|l| {
                        let (pid, cmd) = l.trim_start().split_once(' ')?;
                        cmd.trim_start().starts_with(&exec_prefix).then(|| pid.parse().ok())?
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let signal_all = |sig: i32| {
        for pid in pids() {
            // SAFETY: kill has no memory-safety preconditions; a stale pid
            // just returns ESRCH.
            unsafe { libc::kill(pid, sig) };
        }
    };
    let wait_gone = |ticks: u32| {
        for _ in 0..ticks {
            if pids().is_empty() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        pids().is_empty()
    };
    if pids().is_empty() {
        return None;
    }
    signal_all(libc::SIGTERM);
    if wait_gone(30) {
        return Some(format!("quit running {}", app.name));
    }
    signal_all(libc::SIGKILL);
    if wait_gone(10) {
        return Some(format!("force-quit {} (it ignored a normal quit)", app.name));
    }
    Some(format!(
        "{} is still running (owned by another user?) — removing anyway",
        app.name
    ))
}

/// True when this process has Full Disk Access. Without it macOS refuses to
/// delete another app's container, even as root. The TCC database is only
/// readable with FDA, so opening it is the standard probe.
fn has_full_disk_access() -> bool {
    std::fs::File::open("/Library/Application Support/com.apple.TCC/TCC.db").is_ok()
}

/// Leftovers macOS app-data protection won't let us delete without FDA.
fn is_protected_container(path: &Path, home: Option<&Path>) -> bool {
    let Some(h) = home else { return false };
    let lib = h.join("Library");
    path.parent()
        .is_some_and(|p| p == lib.join("Containers") || p == lib.join("Group Containers"))
}

pub const NEEDS_FDA: &str = "protected by macOS — needs Full Disk Access";

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: SearchDir = d("Preferences", false, false);
    const NAMED: SearchDir = d("Application Support", true, false);
    const GROUP: SearchDir = d("Group Containers", false, true);

    #[test]
    fn matches_bundle_id_variants() {
        let id = Some("com.hnc.discord");
        assert!(entry_matches("com.hnc.Discord.plist", id, "Discord", PLAIN));
        assert!(entry_matches("com.hnc.Discord.helper", id, "Discord", PLAIN));
        assert!(entry_matches("com.hnc.Discord.savedState", id, "Discord", PLAIN));
        assert!(entry_matches("com.hnc.Discord.ABCD-1234.plist", id, "Discord", PLAIN));
        assert!(!entry_matches("com.hnc.Discordant.plist", id, "Discord", PLAIN));
        assert!(!entry_matches("discord", id, "Discord", PLAIN));
        assert!(entry_matches("discord", id, "Discord", NAMED));
        assert!(entry_matches("TEAM123.com.hnc.Discord", id, "Discord", GROUP));
        assert!(!entry_matches("TEAM123.com.hnc.Discord", id, "Discord", PLAIN));
    }

    #[test]
    fn two_part_ids_dont_prefix_match() {
        let id = Some("com.vendor");
        assert!(entry_matches("com.vendor.plist", id, "Vendor", PLAIN));
        assert!(!entry_matches("com.vendor.other.plist", id, "Vendor", PLAIN));
    }

    #[test]
    fn name_suffix_matches_mismatched_bundle_id() {
        let flat = flatten("Cult of the Lamb");
        assert!(flat_name_matches("com.MassiveMonster.CultOfTheLamb", &flat));
        assert!(flat_name_matches("com.MassiveMonster.CultOfTheLamb.plist", &flat));
        assert!(!flat_name_matches("com.apple.CultOfTheLamb", &flat));
        assert!(!flat_name_matches("CultOfTheLamb", &flat));
        assert!(!flat_name_matches("com.x.Lamb", &flat));
        assert!(!flat_name_matches("com.vendor.Notion", &flatten("Notion")));
    }

    #[test]
    fn short_names_never_match_by_name() {
        assert!(!entry_matches("Go", None, "Go", NAMED));
    }

    #[test]
    fn bundle_id_validation() {
        assert!(valid_bundle_id("com.hnc.Discord"));
        assert!(valid_bundle_id("org.mozilla.firefox_beta"));
        assert!(!valid_bundle_id("com.evil\" to quit\ndo shell script \"x"));
        assert!(!valid_bundle_id("nodots"));
    }

    #[test]
    fn mdls_dates_parse() {
        assert_eq!(parse_mdls_date("1970-01-01 00:00:00 +0000"), Some(0));
        assert_eq!(parse_mdls_date("2026-11-28 11:07:13 +0000"), Some(1_795_864_033));
        assert_eq!(parse_mdls_date("1970-01-01 02:00:00 +0200"), Some(0));
        assert_eq!(parse_mdls_date("(null)"), None);
    }

    #[test]
    fn container_detection() {
        let h = Path::new("/Users/x");
        assert!(is_protected_container(Path::new("/Users/x/Library/Containers/com.a.b"), Some(h)));
        assert!(is_protected_container(Path::new("/Users/x/Library/Group Containers/T.com.a.b"), Some(h)));
        assert!(!is_protected_container(Path::new("/Users/x/Library/Preferences/com.a.b.plist"), Some(h)));
    }

    #[test]
    fn protection_rules() {
        assert!(protection(Path::new("/System/Applications/Notes.app"), None).is_some());
        assert!(protection(Path::new("/Applications/Safari.app"), Some("com.apple.Safari")).is_some());
        assert!(protection(Path::new("/Applications/Discord.app"), Some("com.hnc.Discord")).is_none());
    }

    #[test]
    fn leftovers_must_sit_in_library_dirs() {
        assert!(safe_leftover(Path::new("/Library/LaunchDaemons/com.x.y.plist")));
        assert!(!safe_leftover(Path::new("/Library/LaunchDaemons")));
        assert!(!safe_leftover(Path::new("/usr/local/bin/thing")));
        assert!(!safe_leftover(Path::new("/Library/Application Support/X/Y")));
    }

    /// Live smoke test against this machine's /Applications.
    #[test]
    fn list_installed_smoke() {
        let (apps, warnings) = list_installed();
        for w in &warnings {
            eprintln!("warning: {w}");
        }
        eprintln!("found {} apps", apps.len());
        for a in &apps {
            assert!(a.path.is_dir(), "{}", a.path.display());
            if a.name == "__never__" {
                let _ = quit_if_running(a);
            }
            for l in &a.leftovers {
                assert!(safe_leftover(&l.path), "{}", l.path.display());
            }
        }
    }
}
