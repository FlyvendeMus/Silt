//! Helpers shared by every Unix-like backend (Linux, macOS, the BSDs).
//! A non-Unix backend would provide its own equivalents.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Effective UID of the current process.
fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

pub fn is_root() -> bool {
    euid() == 0
}

/// True when a path is owned by another user, so removing it needs root.
/// (Callers already guard on `is_root()`; a missing path needs no sudo.)
pub fn path_needs_root(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(m) => m.uid() != euid(),
        Err(_) => false,
    }
}
