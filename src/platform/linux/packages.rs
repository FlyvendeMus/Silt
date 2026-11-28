//! Linux package inventory: pacman, dpkg, rpm, Flatpak and Snap.

use super::{LinuxDetails, PackageManager};
use crate::packages::{parse_human_size, Package, PkgSource, SourceTone, Uninstall};
use crate::platform::run_capture as capture;

const FLATPAK: PkgSource = PkgSource { name: "flatpak", tone: SourceTone::App };
const SNAP: PkgSource = PkgSource { name: "snap", tone: SourceTone::Other };

fn system_source(pm: PackageManager) -> PkgSource {
    let name = match pm {
        PackageManager::Pacman => "pacman",
        PackageManager::Apt => "apt",
        PackageManager::Dnf => "dnf",
        PackageManager::Zypper => "zypper",
        PackageManager::Nix => "nix",
        PackageManager::Unknown => "unknown",
    };
    PkgSource { name, tone: SourceTone::System }
}

fn system_uninstall(pm: PackageManager, name: &str) -> Option<Uninstall> {
    Some(match pm {
        PackageManager::Pacman => Uninstall::new("pacman", &["-Rns", "--noconfirm", name], true),
        PackageManager::Apt => Uninstall::new("apt-get", &["purge", "-y", name], true),
        PackageManager::Dnf => Uninstall::new("dnf", &["remove", "-y", name], true),
        PackageManager::Zypper => {
            Uninstall::new("zypper", &["--non-interactive", "remove", name], true)
        }
        PackageManager::Nix | PackageManager::Unknown => return None,
    })
}

/// Packages Silt refuses to mark for removal: losing one bricks the system.
const ESSENTIAL: &[&str] = &[
    "base", "filesystem", "glibc", "gcc-libs", "systemd", "systemd-libs", "bash", "coreutils",
    "util-linux", "sudo", "pacman", "dpkg", "apt", "rpm", "dnf", "zypper", "grub", "grub2",
    "shim", "snapd", "flatpak", "dbus", "init", "libc6", "login", "passwd", "mount",
];

/// Arch kernel package names (a `linux-` prefix alone over-matches things
/// like linux-wallpaperengine, so match known kernels exactly).
const ARCH_KERNELS: &[&str] = &[
    "linux", "linux-lts", "linux-zen", "linux-hardened", "linux-rt", "linux-rt-lts",
    "linux-cachyos", "linux-cachyos-bore", "linux-cachyos-lts",
];

fn is_essential(name: &str) -> bool {
    ESSENTIAL.contains(&name)
        || ARCH_KERNELS.contains(&name)
        || name.starts_with("linux-image-") // debian kernels
        || name == "kernel"
        || name.starts_with("kernel-core") // rpm kernels
        || name.starts_with("kernel-default") // suse kernels
}

fn make(pm: PackageManager, name: String, version: String, size: u64, desc: String) -> Package {
    Package {
        id: format!("{}:{name}", system_source(pm)),
        uninstall_ref: name.clone(),
        uninstall: system_uninstall(pm, &name),
        essential: is_essential(&name),
        purge_leftovers: true,
        name,
        version,
        size,
        description: desc,
        source: system_source(pm),
    }
}

/// Enumerate every installed package Silt knows how to list. Returns the
/// packages plus human-readable warnings for sources it had to skip.
pub fn list_installed(profile: &LinuxDetails) -> (Vec<Package>, Vec<String>) {
    let mut pkgs = Vec::new();
    let mut warnings = Vec::new();

    match profile.package_manager {
        PackageManager::Pacman => list_pacman(&mut pkgs, &mut warnings),
        PackageManager::Apt => list_dpkg(&mut pkgs, &mut warnings),
        PackageManager::Dnf | PackageManager::Zypper => {
            list_rpm(profile.package_manager, &mut pkgs, &mut warnings)
        }
        PackageManager::Nix => {
            warnings.push("nix packages aren't supported yet — skipped".into())
        }
        PackageManager::Unknown => {
            warnings.push("no supported system package manager detected".into())
        }
    }
    if profile.has_flatpak {
        list_flatpak(&mut pkgs, &mut warnings);
    }
    if profile.has_snap {
        list_snap(&mut pkgs, &mut warnings);
    }

    (pkgs, warnings)
}

fn list_pacman(pkgs: &mut Vec<Package>, warnings: &mut Vec<String>) {
    let Some(out) = capture("pacman", &["-Qi"]) else {
        warnings.push("pacman -Qi failed — system packages skipped".into());
        return;
    };
    let (mut name, mut version, mut desc) = (String::new(), String::new(), String::new());
    let mut size = 0u64;
    // Blocks are blank-line separated; a trailing "" flushes the last one.
    for line in out.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !name.is_empty() {
                pkgs.push(make(
                    PackageManager::Pacman,
                    std::mem::take(&mut name),
                    std::mem::take(&mut version),
                    size,
                    std::mem::take(&mut desc),
                ));
                size = 0;
            }
            continue;
        }
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let val = val.trim();
        match key.trim() {
            "Name" => name = val.into(),
            "Version" => version = val.into(),
            "Installed Size" => size = parse_human_size(val),
            "Description" => desc = val.into(),
            _ => {}
        }
    }
}

fn list_dpkg(pkgs: &mut Vec<Package>, warnings: &mut Vec<String>) {
    let fmt = "${db:Status-Status}\t${Package}\t${Version}\t${Installed-Size}\t${binary:Summary}\n";
    let Some(out) = capture("dpkg-query", &["-W", &format!("-f={fmt}")]) else {
        warnings.push("dpkg-query failed — system packages skipped".into());
        return;
    };
    for line in out.lines() {
        let mut f = line.splitn(5, '\t');
        let (Some(status), Some(name), Some(version), Some(kib)) =
            (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        if status != "installed" {
            continue;
        }
        let size = kib.trim().parse::<u64>().unwrap_or(0) * 1024;
        let desc = f.next().unwrap_or("").to_string();
        pkgs.push(make(PackageManager::Apt, name.into(), version.into(), size, desc));
    }
}

fn list_rpm(pm: PackageManager, pkgs: &mut Vec<Package>, warnings: &mut Vec<String>) {
    let fmt = "%{NAME}\t%{VERSION}-%{RELEASE}\t%{SIZE}\t%{SUMMARY}\n";
    let Some(out) = capture("rpm", &["-qa", "--queryformat", fmt]) else {
        warnings.push("rpm -qa failed — system packages skipped".into());
        return;
    };
    for line in out.lines() {
        let mut f = line.splitn(4, '\t');
        let (Some(name), Some(version), Some(bytes)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let size = bytes.trim().parse().unwrap_or(0);
        let desc = f.next().unwrap_or("").to_string();
        pkgs.push(make(pm, name.into(), version.into(), size, desc));
    }
}

fn list_flatpak(pkgs: &mut Vec<Package>, warnings: &mut Vec<String>) {
    // Tab-separated when stdout isn't a tty. Includes runtimes: they're often
    // the biggest flatpak disk cost and users should see them.
    let Some(out) = capture("flatpak", &["list", "--columns=application,name,version,size"])
    else {
        warnings.push("flatpak list failed — flatpaks skipped".into());
        return;
    };
    for line in out.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 4 {
            continue;
        }
        let (app_id, name, version, size) = (f[0].trim(), f[1].trim(), f[2].trim(), f[3]);
        if app_id.is_empty() {
            continue;
        }
        let display = if name.is_empty() { app_id } else { name };
        pkgs.push(Package {
            id: format!("flatpak:{app_id}"),
            name: display.to_string(),
            uninstall_ref: app_id.to_string(),
            version: version.to_string(),
            size: parse_human_size(size),
            description: app_id.to_string(),
            source: FLATPAK,
            essential: false,
            uninstall: Some(Uninstall::new(
                "flatpak",
                &["uninstall", "-y", "--noninteractive", "--delete-data", app_id],
                false,
            )),
            // --delete-data already removes the app's data.
            purge_leftovers: false,
        });
    }
}

fn list_snap(pkgs: &mut Vec<Package>, warnings: &mut Vec<String>) {
    let Some(out) = capture("snap", &["list"]) else {
        warnings.push("snap list failed — snaps skipped".into());
        return;
    };
    for line in out.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let (name, version, rev) = (cols[0], cols[1], cols[2]);
        // `snap list` prints no size; the mounted .snap file is the on-disk
        // footprint of the installed revision.
        let size = std::fs::metadata(format!("/var/lib/snapd/snaps/{name}_{rev}.snap"))
            .map(|m| m.len())
            .unwrap_or(0);
        let publisher = cols.get(4).copied().unwrap_or("");
        pkgs.push(Package {
            id: format!("snap:{name}"),
            name: name.to_string(),
            uninstall_ref: name.to_string(),
            version: version.to_string(),
            size,
            description: if publisher.is_empty() {
                String::new()
            } else {
                format!("published by {publisher}")
            },
            source: SNAP,
            essential: name == "snapd" || name.starts_with("core"),
            uninstall: Some(Uninstall::new("snap", &["remove", "--purge", name], true)),
            purge_leftovers: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn essential_guard() {
        assert!(is_essential("glibc"));
        assert!(is_essential("linux"));
        assert!(is_essential("linux-lts"));
        assert!(is_essential("kernel-core"));
        assert!(is_essential("linux-image-6.1.0-18-amd64"));
        assert!(!is_essential("linux-firmware"));
        assert!(!is_essential("linux-wallpaperengine-git-debug"));
        assert!(!is_essential("htop"));
    }
}
