```
    ░▒▓█  silt  █▓▒░
  sift · settle · clean
```

**Tired of bulky storage cleaners that need subscriptions and are slow to use? Look no further! Silt is here.**

Silt is a free, open-source storage cleaner that lives in your terminal. It's a single ~2MB static binary written in Rust. It has no dependencies, no accounts and no subscriptions. It starts instantly, scans fast, and shows you what's eating your disk in a clear and understandable way. You mark what you want gone, from directories, curated cleanup targets or installed packages, and clear it all with one confirmation.

**Why Silt is different**

- **Fast and tiny.** One Rust binary, instant startup, no daemon, no GUI toolkit.
- **Safe by design.** A fixed target registry is the only source of deletable paths, risk tiers separate Safe from Caution, and Silt never runs as root.
- **Distro-aware.** Purges package manager caches (pacman, apt, etc.), Flatpak, containers, logs and user caches the right way.
- **Yours to keep.** With an MIT license you can modify, share, tweak and contribute to making the best storage cleaner there is.

## Install

One command, any Linux distro (x86_64 or aarch64), no dependencies, latest release:

```bash
curl -fsSL https://github.com/Rainhexer/Silt/releases/latest/download/install.sh | sh
```

Downloads a ~2MB static binary to `/usr/local/bin` (or `~/.local/bin` if not writable) and makes `silt` available in your terminal.

Re-run the same command to update to the latest release.

### From source (Bleeding-Edge)

```bash
cargo install --git https://github.com/Rainhexer/Silt
```

## Use

```bash
silt                              # interactive TUI
silt --json --root /              # headless scan report
silt --all-safe                   # clean safe targets
silt --target=cache-npm           # clean one target by id
silt --list-targets               # list what can be cleaned
```

Headless cleanup deletes immediately — it prints the plan, then executes it.
There is no dry-run mode. In the TUI, deletion happens only after an explicit
`y` on the confirmation.

Five tabs (Tab/Shift-Tab, 1-5): **Directories** (ncdu-style drill), **Targets** (curated
targets with risk tiers), **Packages** (installed packages), **System**
(mounts/pressure), **Log** (action log).

Mark items with `Space` in Directories, Targets and Packages. Selections
persist across tabs and are summarized in a box at the bottom. `Enter` (from
any tab) opens one confirmation covering everything selected.

Safe targets are bulk-selectable; Caution targets require per-item confirmation.
Vim keys (`j/k/h/l`), 8 live-switchable themes (`t`/`T`).

## Architecture

```
src/
  main.rs       CLI
  app.rs        state + event loop
  scanner/      walker + mounts
  targets/      fixed registry (sole deletion authority)
  ui/           ratatui rendering
```

The target registry is the only source of deletable paths. Never runs as root.

## License

[MIT](LICENSE)
