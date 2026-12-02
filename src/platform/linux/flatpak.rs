//! Unused Flatpak runtimes.

use std::collections::{HashMap, HashSet};

use super::LinuxDetails;
use crate::platform::run_capture;
use crate::targets::{Category, CleanupAction, CleanupTarget, RiskTier};

/// One installed ref from `flatpak list`.
struct Installed {
    /// `name/arch/branch`
    ref_: String,
    is_app: bool,
    size: u64,
}

/// What a ref's metadata says it depends on.
#[derive(Default)]
struct Meta {
    /// runtime= / sdk= refs (`name/arch/branch`).
    deps: Vec<String>,
    /// [ExtensionOf] ref, without the `app/` / `runtime/` prefix.
    extension_of: Option<String>,
    /// `[Extension <name>]` points this ref offers.
    ext_points: Vec<String>,
}

pub fn detect(profile: &LinuxDetails) -> Vec<CleanupTarget> {
    if !profile.has_flatpak {
        return Vec::new();
    }

    let Some(installed) = list_installed() else {
        return Vec::new();
    };
    let unused = unused_runtimes(&installed);
    if unused.is_empty() {
        return Vec::new();
    }
    let size: u64 = unused.iter().map(|i| i.size).sum();

    vec![CleanupTarget {
        id: "flatpak-unused".into(),
        label: format!("Flatpak: unused runtimes ({})", unused.len()),
        category: Category::PackageManager,
        risk: RiskTier::Safe,
        paths: Vec::new(),
        // Estimate from our own dependency walk; flatpak makes the final call.
        size_bytes: Some(size),
        action: CleanupAction::RunCommand {
            cmd: "flatpak".into(),
            args: vec![
                "uninstall".into(),
                "--unused".into(),
                "--noninteractive".into(),
            ],
            needs_root: false,
        },
        description: "Uninstall Flatpak runtimes no installed app depends on".into(),
    }]
}

fn list_installed() -> Option<Vec<Installed>> {
    let out = run_capture(
        "flatpak",
        &["list", "--columns=ref,application,runtime,size"],
    )?;
    let mut v = Vec::new();
    for line in out.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 || cols[0].trim().is_empty() {
            continue;
        }
        v.push(Installed {
            ref_: cols[0].trim().to_string(),
            // Apps are the rows that name a runtime they run on.
            is_app: !cols[2].trim().is_empty(),
            size: parse_size(cols[3]),
        });
    }
    Some(v)
}

fn unused_runtimes(installed: &[Installed]) -> Vec<&Installed> {
    let metas: HashMap<&str, Meta> = installed
        .iter()
        .map(|i| (i.ref_.as_str(), read_meta(&i.ref_)))
        .collect();
    let by_ref: HashMap<&str, &Installed> =
        installed.iter().map(|i| (i.ref_.as_str(), i)).collect();

    // Seed: everything apps need. Walk runtimes' own deps, then pull in
    // extensions of anything kept. Conservative: sdk= counts as a dependency.
    let mut kept: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = installed
        .iter()
        .filter(|i| i.is_app)
        .map(|i| i.ref_.clone())
        .collect();
    while let Some(r) = queue.pop() {
        let Some(meta) = metas.get(r.as_str()) else {
            continue;
        };
        let mut next: Vec<String> = meta.deps.clone();
        for other in installed.iter().filter(|o| !o.is_app) {
            let om = &metas[other.ref_.as_str()];
            let by_of = om.extension_of.as_deref() == Some(r.as_str());
            let oname = other.ref_.split('/').next().unwrap_or("");
            let by_point = meta
                .ext_points
                .iter()
                .any(|p| oname == p || oname.starts_with(&format!("{p}.")));
            if by_of || by_point {
                next.push(other.ref_.clone());
            }
        }
        for n in next {
            if by_ref.contains_key(n.as_str()) && kept.insert(n.clone()) {
                queue.push(n);
            }
        }
    }

    installed
        .iter()
        .filter(|i| !i.is_app && !kept.contains(&i.ref_))
        .collect()
}

fn read_meta(ref_: &str) -> Meta {
    let mut m = Meta::default();
    let Some(text) = run_capture("flatpak", &["info", "--show-metadata", ref_]) else {
        return m;
    };
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.to_string();
            if let Some(name) = s.strip_prefix("Extension ") {
                // Skip sub-sections like `Extension foo.bar` only if odd.
                m.ext_points.push(name.trim().to_string());
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match (section.as_str(), k) {
            ("Application" | "Runtime", "runtime" | "sdk") => m.deps.push(v.to_string()),
            ("ExtensionOf", "ref") => {
                m.extension_of = Some(
                    v.trim_start_matches("runtime/")
                        .trim_start_matches("app/")
                        .to_string(),
                );
            }
            _ => {}
        }
    }
    m
}

/// Parse flatpak's decimal human sizes ("1.7 GB", "649.7 kB", "12 bytes").
fn parse_size(s: &str) -> u64 {
    let s = s.trim().replace('\u{a0}', " ");
    let mut it = s.split_whitespace();
    let Some(num) = it.next().and_then(|n| n.replace(',', ".").parse::<f64>().ok()) else {
        return 0;
    };
    let mult = match it.next().unwrap_or("") {
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => 1.0,
    };
    (num * mult) as u64
}
