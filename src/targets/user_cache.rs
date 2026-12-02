//! User cache breakdown: browser caches, thumbnails, and language toolchain
//! build caches, each sized individually. The cache root comes from
//! `dirs::cache_dir()` (`~/.cache` on Linux, `~/Library/Caches` on macOS);
//! which subdirectories are worth naming is up to the platform backend.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{Category, CleanupAction, CleanupTarget, RiskTier};
use crate::platform;

pub fn detect() -> Vec<CleanupTarget> {
    let mut targets = Vec::new();
    let Some(home) = dirs::home_dir() else {
        return targets;
    };
    let known_caches = platform::known_user_caches();
    let cache_root = dirs::cache_dir().unwrap_or_else(|| home.join(".cache"));

    for (subdir, label) in known_caches {
        let path = cache_root.join(subdir);
        if path.is_dir() {
            targets.push(cache_target(
                format!("cache-{}", subdir.to_lowercase().replace(['/', ' '], "-")),
                (*label).to_string(),
                path,
            ));
        }
    }

    // npm keeps its cache in ~/.npm (_cacache), not ~/.cache.
    let npm = home.join(".npm/_cacache");
    if npm.is_dir() {
        targets.push(cache_target("cache-npm".into(), "npm cache".into(), npm));
    }

    // cargo: registry cache + src are regenerable; leave build target dirs
    // alone (they belong to projects, not a global cache).
    let cargo = home.join(".cargo/registry");
    if cargo.is_dir() {
        targets.push(CleanupTarget {
            id: "cache-cargo-registry".into(),
            label: "Cargo registry cache".into(),
            category: Category::UserCache,
            risk: RiskTier::Safe,
            paths: vec![cargo.join("cache"), cargo.join("src")],
            size_bytes: None,
            action: CleanupAction::DeletePathContents(vec![
                cargo.join("cache"),
                cargo.join("src"),
            ]),
            description: "Delete downloaded crate archives and unpacked sources".into(),
        });
    }

    // Remainder of the cache root not covered above, as one catch-all
    // target. A known entry like `Google/Chrome` claims its whole top-level
    // dir so the catch-all never overlaps a named target.
    let known_tops: HashSet<&str> = known_caches
        .iter()
        .filter_map(|(s, _)| s.split('/').next())
        .collect();
    if let Ok(entries) = std::fs::read_dir(&cache_root) {
        let others: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                !known_tops.contains(name.as_ref()) && !platform::skip_user_cache(&name)
            })
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        if !others.is_empty() {
            let shown = display_home(&cache_root);
            targets.push(CleanupTarget {
                id: "cache-other".into(),
                label: format!("Other {shown} dirs ({})", others.len()),
                category: Category::UserCache,
                risk: RiskTier::Moderate,
                paths: others.clone(),
                size_bytes: None,
                action: CleanupAction::DeletePaths(others),
                description: format!(
                    "Delete remaining {shown} subdirectories (apps recreate on demand)"
                ),
            });
        }
    }

    targets
}

/// `/home/me/.cache` → `~/.cache`, for labels.
fn display_home(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(PathBuf::from)) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
    }
}

fn cache_target(id: String, label: String, path: PathBuf) -> CleanupTarget {
    CleanupTarget {
        id,
        label,
        category: Category::UserCache,
        risk: RiskTier::Safe,
        description: format!("Delete contents of {}", path.display()),
        action: CleanupAction::DeletePathContents(vec![path.clone()]),
        paths: vec![path],
        size_bytes: None,
    }
}
