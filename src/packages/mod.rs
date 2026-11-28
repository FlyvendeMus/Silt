//! Installed-package model shared by every platform. Backends build
//! `Package`s (see `platform::<os>::packages`); listing is read-only and
//! uninstalls run through the same confirm + sudo-gate flow as every other
//! deletion in Silt.

use std::fmt;
use std::path::PathBuf;

/// Where a package came from. Backends define their own sources; the UI only
/// needs a label and a colour hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PkgSource {
    /// Short label shown in lists: `"pacman"`, `"flatpak"`, `"brew"`, …
    pub name: &'static str,
    pub tone: SourceTone,
}

/// Colour hint for a package source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTone {
    /// The OS's primary package manager.
    System,
    /// Sandboxed app stores (Flatpak) and app bundles (Homebrew casks).
    App,
    /// Secondary stores (Snap).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Other,
}

impl fmt::Display for PkgSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

/// How to remove a package.
#[derive(Debug, Clone)]
pub struct Uninstall {
    pub cmd: String,
    pub args: Vec<String>,
    pub needs_root: bool,
}

impl Uninstall {
    pub fn new(cmd: &str, args: &[&str], needs_root: bool) -> Self {
        Uninstall {
            cmd: cmd.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            needs_root,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Package {
    /// Unique key across sources: `"<source>:<uninstall_ref>"`.
    pub id: String,
    /// Human display name.
    pub name: String,
    /// Identifier the package manager knows it by.
    pub uninstall_ref: String,
    pub version: String,
    pub size: u64,
    pub description: String,
    pub source: PkgSource,
    /// Core system package — Silt refuses to mark these for removal.
    pub essential: bool,
    /// None = a source Silt can list but not remove.
    pub uninstall: Option<Uninstall>,
    /// After uninstalling, also purge exact-name per-user data dirs
    /// (`platform::leftover_dirs`). Off for sources that clean up after
    /// themselves.
    pub purge_leftovers: bool,
}

impl Package {
    /// Uninstall command as (program, args, needs_root).
    pub fn uninstall_command(&self) -> Option<(String, Vec<String>, bool)> {
        self.uninstall
            .as_ref()
            .map(|u| (u.cmd.clone(), u.args.clone(), u.needs_root))
    }

    /// True when removing this package will invoke sudo.
    pub fn needs_root(&self) -> bool {
        self.uninstall.as_ref().is_some_and(|u| u.needs_root)
    }

    /// Leftover per-user data dirs to purge after uninstalling. Exact-name
    /// matches only.
    pub fn leftover_dirs(&self) -> Vec<PathBuf> {
        if !self.purge_leftovers {
            return Vec::new();
        }
        crate::platform::leftover_dirs(&self.name)
    }
}

/// Sort order for the Packages tab. `s` cycles through these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PkgSort {
    Size,
    Name,
    Source,
}

impl PkgSort {
    pub fn next(self) -> PkgSort {
        match self {
            PkgSort::Size => PkgSort::Name,
            PkgSort::Name => PkgSort::Source,
            PkgSort::Source => PkgSort::Size,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PkgSort::Size => "size",
            PkgSort::Name => "name",
            PkgSort::Source => "source",
        }
    }
}

/// Enumerate every installed package the current platform knows how to list.
pub fn list_installed(profile: &crate::platform::SystemProfile) -> (Vec<Package>, Vec<String>) {
    crate::platform::packages(profile)
}

/// Parse "12.34 MiB" / "962.6 MB" / "690 B" (binary and decimal units;
/// tolerates the non-breaking space g_format_size emits).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_human_size(s: &str) -> u64 {
    let s = s.replace('\u{00A0}', " ");
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let num: f64 = num.replace(',', ".").parse().unwrap_or(0.0);
    let mult: f64 = match unit.trim() {
        "" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024f64.powi(2),
        "GiB" => 1024f64.powi(3),
        "TiB" => 1024f64.powi(4),
        _ => 1.0,
    };
    (num * mult) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_sizes_parse() {
        assert_eq!(parse_human_size("690 B"), 690);
        assert_eq!(parse_human_size("6.48 MiB"), 6794772);
        assert_eq!(parse_human_size("1 GiB"), 1073741824);
        // flatpak emits a non-breaking space and decimal units
        assert_eq!(parse_human_size("319.1\u{00A0}MB"), 319100000);
        assert_eq!(parse_human_size("2,5 GB"), 2500000000);
        assert_eq!(parse_human_size(""), 0);
    }

    /// Live smoke test: inventory the running system without panicking.
    #[test]
    fn list_installed_smoke() {
        let profile = crate::platform::SystemProfile::detect();
        let (pkgs, warnings) = list_installed(&profile);
        for w in &warnings {
            eprintln!("warning: {w}");
        }
        eprintln!("found {} packages", pkgs.len());
        for p in &pkgs {
            assert!(!p.id.is_empty());
            assert!(!p.name.is_empty());
        }
    }
}
