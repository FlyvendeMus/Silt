//! Data left behind by apps that are no longer installed: preferences,
//! containers, caches, launch agents and helper tools named after a bundle id
//! that no installed app or package claims.
//!
//! The bar for calling something an orphan is deliberately high. A candidate
//! must look like a reverse-DNS bundle id, must not belong to Apple, and must
//! share neither an id nor a vendor prefix with anything Spotlight or the
//! package database knows about. If Spotlight's app index looks incomplete
//! the whole scan is skipped rather than guessing.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::apps::{app_roots, bundle_id_of, find_bundles, safe_leftover, SearchDir, SUFFIXES, SYSTEM_DIRS, USER_DIRS};
use crate::platform::run_capture;
use crate::targets::{Category, CleanupAction, CleanupTarget, RiskTier};

/// Leading id components that real bundle ids use. Anything else (a folder
/// called `Firefox.Profiles`) is not treated as an id.
const TLDS: &[&str] = &[
    "com", "org", "net", "io", "app", "dev", "me", "co", "ai", "edu", "de", "uk", "fr", "jp",
    "nl", "se", "dk", "no", "fi", "ru", "cn", "tv", "us", "eu", "ch", "it", "es", "pl", "at",
    "be", "ca", "au", "gg", "sh", "xyz",
];

/// Ids that belong to the OS or to SDKs embedded in many apps. They have no
/// single owning app, so "its app is gone" proves nothing.
const NOT_APP_IDS: &[&str] = &[
    "org.cups.",
    "org.sparkle-project.",
    "com.amplitude.",
    "com.segment.",
    "com.firebase.",
    "com.breakpad.",
    "com.crashlytics.",
    "io.sentry.",
    "com.example.",
];

#[derive(Default)]
struct Group {
    paths: Vec<PathBuf>,
    /// Holds app data that could include user documents or saves.
    user_data: bool,
    /// Big enough in principle to deserve its own line.
    major: bool,
}

pub fn detect() -> Vec<CleanupTarget> {
    let Some(installed) = Installed::load() else {
        return Vec::new();
    };
    let home = dirs::home_dir();
    let fda = super::has_full_disk_access();

    let mut dirs: Vec<(PathBuf, SearchDir)> = Vec::new();
    if let Some(h) = &home {
        dirs.extend(USER_DIRS.iter().map(|s| (h.join("Library").join(s.rel), *s)));
    }
    dirs.extend(SYSTEM_DIRS.iter().map(|s| (Path::new("/Library").join(s.rel), *s)));

    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for (dir, spec) in dirs {
        // Their contents are unreadable and undeletable without Full Disk
        // Access, so offering them would only produce failures.
        if !fda && matches!(spec.rel, "Containers" | "Group Containers") {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let is_launchd = matches!(spec.rel, "LaunchAgents" | "LaunchDaemons");
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(key) = entry_key(&name, spec.group) else { continue };
            let dead_exec = is_launchd && launchd_target_missing(&path);
            if !dead_exec && installed.claims(&key) {
                continue;
            }
            if !safe_leftover(&path) {
                continue;
            }
            let g = groups.entry(key).or_default();
            g.user_data |= matches!(spec.rel, "Application Support" | "Containers" | "Group Containers");
            g.major |= g.user_data || (spec.rel == "Caches" && path.is_dir());
            g.paths.push(path);
        }
    }

    let mut targets = Vec::new();
    let mut minor: Vec<PathBuf> = Vec::new();
    let mut minor_count = 0usize;
    for (key, g) in groups {
        if g.major {
            let n = g.paths.len();
            targets.push(CleanupTarget {
                id: format!("leftover-{key}"),
                label: format!("Leftovers of {key}"),
                category: Category::Leftovers,
                risk: if g.user_data { RiskTier::Caution } else { RiskTier::Moderate },
                paths: g.paths.clone(),
                size_bytes: None,
                action: CleanupAction::DeletePaths(g.paths),
                description: format!(
                    "No installed app uses {key}. Delete its {n} leftover item(s){}",
                    if g.user_data { " — may include saves or documents" } else { "" }
                ),
            });
        } else {
            minor_count += 1;
            minor.extend(g.paths);
        }
    }
    if !minor.is_empty() {
        targets.push(CleanupTarget {
            id: "leftover-small".into(),
            label: format!("Leftover preferences & agents ({minor_count} removed apps)"),
            category: Category::Leftovers,
            risk: RiskTier::Moderate,
            paths: minor.clone(),
            size_bytes: None,
            action: CleanupAction::DeletePaths(minor),
            description: "Preferences, logs, saved state and launch entries for apps that \
                          are no longer installed"
                .into(),
        });
    }
    targets
}

/// Everything that proves an id is still in use.
struct Installed {
    ids: HashSet<String>,
    vendors: HashSet<String>,
    /// Letters-and-digits form of installed app and install-folder names, for
    /// installs with no bundle id (GOG/Steam games in plain folders).
    names: Vec<String>,
}

impl Installed {
    /// None when the Spotlight index can't be trusted.
    fn load() -> Option<Self> {
        let listing = run_capture(
            "mdfind",
            &["kMDItemContentTypeTree == 'com.apple.application-bundle'"],
        )?;
        let indexed: Vec<&str> = listing.lines().filter(|l| !l.is_empty()).collect();
        if indexed.is_empty() {
            return None;
        }
        // An index still being rebuilt would make real apps look absent.
        let mut on_disk = Vec::new();
        find_bundles(Path::new("/Applications"), 0, 2, &mut on_disk);
        let seen: HashSet<&Path> = indexed.iter().map(Path::new).collect();
                if on_disk
            .iter()
            .filter(|b| b.parent() == Some(Path::new("/Applications")))
            .filter(|b| b.extension().is_some_and(|e| e == "app"))
            .any(|b| !seen.contains(b.as_path()))
        {
            return None;
        }

        let mut args: Vec<&str> = vec!["-name", "kMDItemCFBundleIdentifier", "-raw"];
        args.extend(indexed.iter().copied());
        let out = run_capture("mdls", &args)?;
        let vals: Vec<&str> = out.split('\0').map(str::trim).filter(|s| !s.is_empty()).collect();
        if vals.len() != indexed.len() {
            return None;
        }
        let mut ids: HashSet<String> = vals
            .into_iter()
            .filter(|v| *v != "(null)")
            .map(str::to_ascii_lowercase)
            .collect();
        // Bundles Spotlight doesn't list (extension-less folders, unindexed
        // volumes): ask the bundle itself.
        let mut bundles = Vec::new();
        for (root, max) in app_roots(dirs::home_dir().as_deref()) {
            find_bundles(&root, 0, max, &mut bundles);
        }
        ids.extend(
            bundles
                .iter()
                .filter(|b| !seen.contains(b.as_path()))
                .filter_map(|b| bundle_id_of(b)),
        );
        // Installer packages (Java, Python, drivers) own prefs without an app.
        if let Some(pkgs) = run_capture("pkgutil", &["--pkgs"]) {
            ids.extend(pkgs.lines().map(|l| l.trim().to_ascii_lowercase()));
        }
        let vendors = ids.iter().filter_map(|i| vendor(i)).collect();
        let mut names: Vec<String> = bundles.iter().filter_map(|b| squash_name(b)).collect();
        if let Ok(rd) = std::fs::read_dir("/Applications") {
            names.extend(rd.flatten().filter_map(|e| squash_name(&e.path())));
        }
        Some(Installed { ids, vendors, names })
    }

    fn claims(&self, key: &str) -> bool {
        let flat: String = key.chars().filter(char::is_ascii_alphanumeric).collect();
        self.names.iter().any(|n| flat.contains(n.as_str()))
            || self.vendors.contains(vendor(key).as_deref().unwrap_or(""))
            || self.ids.iter().any(|i| {
                i == key
                    || key.strip_prefix(i.as_str()).is_some_and(|r| r.starts_with('.'))
                    || i.strip_prefix(key).is_some_and(|r| r.starts_with('.'))
            })
    }
}

/// Lowercase alphanumerics of an app or folder name; None when too short to
/// match safely.
fn squash_name(p: &Path) -> Option<String> {
    let stem = p.file_stem()?.to_string_lossy();
    let n: String = stem.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    (n.len() >= 5).then_some(n)
}

/// `com.vendor` from `com.vendor.app.helper`.
fn vendor(id: &str) -> Option<String> {
    let mut p = id.split('.');
    Some(format!("{}.{}", p.next()?, p.next()?))
}

/// Lowercased bundle id a Library entry is named after, or None when the
/// name isn't one (or is Apple's).
fn entry_key(name: &str, group_container: bool) -> Option<String> {
    let mut s = name;
    for suf in SUFFIXES {
        if let Some(x) = s.strip_suffix(suf) {
            s = x;
            break;
        }
    }
    let mut s = s.to_string();
    if group_container {
        if let Some((first, rest)) = s.split_once('.') {
            let team_id = first.len() == 10 && first.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            if team_id || first == "group" {
                s = rest.to_string();
            }
        }
    }
    // ByHost: com.vendor.app.<machine UUID>
    if let Some((head, last)) = s.rsplit_once('.') {
        if last.len() == 36 && last.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            s = head.to_string();
        }
    }
    let s = s.to_ascii_lowercase();
    let top = s.split('.').next()?;
    let plausible = super::apps::valid_bundle_id(&s) && s.matches('.').count() >= 2 && TLDS.contains(&top);
    let reserved = s.starts_with("com.apple.") || NOT_APP_IDS.iter().any(|p| s.starts_with(p));
    (plausible && !reserved).then_some(s)
}

/// A launchd plist whose executable no longer exists.
fn launchd_target_missing(plist: &Path) -> bool {
    if plist.extension().is_none_or(|e| e != "plist") {
        return false;
    }
    let Some(json) = run_capture("plutil", &["-convert", "json", "-o", "-", &plist.to_string_lossy()])
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return false;
    };
    let exec = json["Program"]
        .as_str()
        .or_else(|| json["ProgramArguments"].get(0).and_then(Value::as_str));
    let Some(exec) = exec else { return false };
    let exec = Path::new(exec);
    exec.is_absolute()
        && !["/System", "/usr", "/bin", "/sbin", "/Volumes", "/Library/Apple"]
            .iter()
            .any(|p| exec.starts_with(p))
        && !exec.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_from_entry_names() {
        assert_eq!(entry_key("com.Wizards.MTGA", false).as_deref(), Some("com.wizards.mtga"));
        assert_eq!(entry_key("com.x.App.plist", false).as_deref(), Some("com.x.app"));
        assert_eq!(entry_key("com.x.App.savedState", false).as_deref(), Some("com.x.app"));
        assert_eq!(
            entry_key("com.x.App.ABCDEF01-2345-6789-ABCD-EF0123456789.plist", false).as_deref(),
            Some("com.x.app")
        );
        assert_eq!(entry_key("ABCDE12345.com.x.App", true).as_deref(), Some("com.x.app"));
        assert_eq!(entry_key("group.com.x.App", true).as_deref(), Some("com.x.app"));
        assert_eq!(entry_key("com.apple.Safari", false), None);
        assert_eq!(entry_key("Firefox", false), None);
        assert_eq!(entry_key("org.cups.printers.plist", false), None);
        assert_eq!(entry_key("com.segment.storage.x.plist", false), None);
        assert_eq!(entry_key("com.vendor", false), None);
        assert_eq!(entry_key("foo.bar.baz", false), None, "unknown TLD");
    }

    #[test]
    fn claims_by_id_prefix_and_vendor() {
        let ids: HashSet<String> = ["com.google.chrome".to_string(), "org.mozilla.firefox".into()].into();
        let vendors = ids.iter().filter_map(|i| vendor(i)).collect();
        let inst = Installed { ids, vendors, names: vec!["cultofthelamb".into()] };
        assert!(inst.claims("com.google.chrome.helper"));
        assert!(inst.claims("com.google.keystone"), "same vendor stays");
        assert!(inst.claims("org.mozilla.crashreporter"));
        assert!(!inst.claims("com.wizards.mtga"));
        assert!(inst.claims("com.massivemonster.cultofthelamb"), "name match");
    }

    /// Live run against this machine; prints what it would offer.
    #[test]
    fn detect_smoke() {
        eprintln!("index trusted: {}", Installed::load().is_some());
        for t in detect() {
            eprintln!("{:?} {} ({} paths)", t.risk, t.label, t.paths.len());
            assert!(t.paths.iter().all(|p| safe_leftover(p)));
            if t.id == "leftover-small" {
                for p in &t.paths {
                    eprintln!("  small: {}", p.display());
                }
            }
        }
    }
}
