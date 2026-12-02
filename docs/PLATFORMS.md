# Platforms

Silt supports **Linux** and **macOS**. This page explains how platform
support is organised and how to add a new OS.

## The rule

All OS-specific code lives in `src/platform/`. Everything else (scanner,
UI, the target registry, the deletion engine, config) is shared and must
stay platform-agnostic. A fix in shared code applies to every OS.

If you're about to write `#[cfg(target_os = ...)]`, a hardcoded system
path, or a call to an OS tool outside `src/platform/`, put it behind the
`Platform` trait instead.

## How it fits together

```
src/platform/
  mod.rs      Platform trait, backend selection, SystemProfile, helpers
  unix.rs     shared by every Unix-like backend (root check, file ownership)
  linux/      Linux backend
  macos/      macOS backend
```

- **One backend per binary.** `platform/mod.rs` chooses the backend with
  `#[cfg(target_os)]`, and only that module is compiled. A macOS binary
  contains no Linux code and the reverse is also true, so each download only
  has what its platform needs.
- **The trait is the contract.** Each backend is a unit struct that
  implements `Platform`. If a backend is missing a method, the build fails
  on that platform, and CI builds every platform.
- **Callers never name a backend.** Shared code calls the free functions
  in `platform` (`platform::targets()`, `platform::packages()`,
  `platform::open_in_file_manager()`, …), which forward to the backend
  compiled into that binary.
- **Platform-only dependencies** go under
  `[target.'cfg(...)'.dependencies]` in `Cargo.toml`.

### What a backend provides

| Item                       | Purpose                                                        |
|----------------------------|----------------------------------------------------------------|
| `NAME`                     | `"linux"`, `"macos"`. Shown in `--profile`                     |
| `OPEN_COMMAND`             | Opens a path in the file manager (`xdg-open`, `open`)          |
| `Details` + `detect()`     | Platform-specific profile fields (package manager, …)          |
| `info_rows()`              | Extra rows for the System tab                                  |
| `targets()`                | Platform-only cleanup targets (package caches, logs, trash)    |
| `packages()`               | Installed-package inventory for the Packages tab              |
| `known_user_caches()`      | Named subdirectories of the user cache dir                     |
| `skip_user_cache()`        | Cache dirs the catch-all target must never touch               |
| `leftover_dirs()`          | Per-user data to purge after uninstalling a package            |
| `HAS_APPS` + `apps()`      | Optional: app inventory + leftovers for the Apps tab           |
| `quit_app()`               | Optional: ask a running app to quit before deep uninstall      |
| `default_scan_excludes()`  | Pseudo-filesystems and mount roots to skip                     |
| `protected_paths()`        | Paths a recursive delete must refuse                           |
| `hide_mount()`             | Mounts to hide (pseudo-fs, OS-internal volumes)                |

The shared code covers the rest: user caches under `dirs::cache_dir()`,
npm/cargo caches, Docker/Podman, the scanner and the whole UI.

## Adding a platform

Example: FreeBSD.

1. **Backend.** Create `src/platform/freebsd/mod.rs` with
   `pub struct FreeBsd;` and `impl Platform for FreeBsd`. Copy the macOS
   backend to start; it's the smallest. Split large parts into submodules,
   for example `targets.rs` and `packages.rs`.
2. **Select it.** In `src/platform/mod.rs`, add the backend:
   ```rust
   #[cfg(target_os = "freebsd")]
   mod freebsd;
   #[cfg(target_os = "freebsd")]
   pub type Current = freebsd::FreeBsd;
   ```
   Then add `target_os = "freebsd"` to the `compile_error!` guard.
3. **Release.** Add the Rust target triple to the matrix in
   `.github/workflows/release.yml`, and the OS to `ci.yml`.
4. **Installer.** Add one line to the `uname -s` case in `install.sh`
   that maps the OS to its triple suffix.

A non-Unix OS such as Windows also needs its own version of `platform/unix.rs`
(the root check and ownership check). The sudo escalation in
`targets/mod.rs` is Unix-specific today and would need to be moved behind the
trait.

## Platform notes

**Linux.** Detects pacman, apt, dnf, zypper and nix. Supports the systemd
journal, core dumps, old Debian kernels, Flatpak and Snap. Release binaries
are static musl builds.

**macOS.** Homebrew formulae and casks appear in the Packages tab, and
the Apps tab lists every `.app` (plus bundle-less folders in
`/Applications`, linked apps, loose apps in Downloads/Desktop/Documents,
game-launcher installs and Caskroom apps) with the files each one scatters
across `~/Library` and `/Library`.

Targets include `brew cleanup`, `brew autoremove`, Xcode DerivedData,
DeviceSupport, Archives (Caution), simulator caches, unavailable
simulators, `~/Library/Logs`, crash reports, the Trash, Android SDK parts,
Unity and Claude VM caches, Electron/Chromium web caches, old installers in
Downloads, iOS backups and Mail downloads (Full Disk Access), staged macOS
updates and Time Machine local snapshots. Shared developer targets cover
Gradle, Bun, NuGet, Ollama models, pipx, extra rustup toolchains and
per-project `node_modules`, `target/` and virtualenvs.

**Leftovers.** Library entries named after a bundle id that no installed app,
package receipt or app name claims are offered as "Leftovers of …" targets.
The check is skipped entirely when Spotlight's app index looks incomplete.
`com.apple.*`, system and SDK ids are never touched, and containers need Full
Disk Access. Reading `~/.Trash` also requires it; without it the Trash target
falls back to asking Finder. Config lives in
`~/Library/Application Support/silt/config.toml`.
