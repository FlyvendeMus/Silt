//! In-app text selection. With mouse capture on (needed for wheel scroll on
//! macOS terminals) the terminal can't select text itself, so we track drags,
//! highlight the cells, and copy the covered text to the clipboard.

use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use std::io::Write;
use std::process::{Command, Stdio};

/// Anchor and cursor as (col, row).
pub type Sel = ((u16, u16), (u16, u16));

/// Normalise to (start, end) in reading order.
fn ordered(sel: Sel) -> ((u16, u16), (u16, u16)) {
    let (a, b) = sel;
    if (a.1, a.0) <= (b.1, b.0) {
        (a, b)
    } else {
        (b, a)
    }
}

fn row_span(buf: &Buffer, sel: Sel, row: u16) -> Option<(u16, u16)> {
    let ((sc, sr), (ec, er)) = ordered(sel);
    if row < sr || row > er {
        return None;
    }
    let last = buf.area.width.saturating_sub(1);
    let from = if row == sr { sc } else { 0 };
    let to = if row == er { ec } else { last };
    Some((from.min(last), to.min(last)))
}

pub fn highlight(buf: &mut Buffer, sel: Sel) {
    let ((_, sr), (_, er)) = ordered(sel);
    for row in sr..=er.min(buf.area.height.saturating_sub(1)) {
        if let Some((from, to)) = row_span(buf, sel, row) {
            for col in from..=to {
                if let Some(cell) = buf.cell_mut((col, row)) {
                    cell.modifier.insert(Modifier::REVERSED);
                }
            }
        }
    }
}

pub fn extract(buf: &Buffer, sel: Sel) -> String {
    let ((_, sr), (_, er)) = ordered(sel);
    let mut lines = Vec::new();
    for row in sr..=er.min(buf.area.height.saturating_sub(1)) {
        let mut line = String::new();
        if let Some((from, to)) = row_span(buf, sel, row) {
            for col in from..=to {
                if let Some(cell) = buf.cell((col, row)) {
                    line.push_str(cell.symbol());
                }
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

fn pipe_to(cmd: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).is_err() {
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Copy to the system clipboard. Native tool first, OSC 52 as a fallback
/// (works over SSH and in terminals that allow it).
pub fn copy(text: &str) {
    if text.is_empty() {
        return;
    }
    let done = pipe_to("pbcopy", &[], text)
        || pipe_to("wl-copy", &[], text)
        || pipe_to("xclip", &["-selection", "clipboard"], text)
        || pipe_to("xsel", &["--clipboard", "--input"], text);
    if !done {
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
        let _ = out.flush();
    }
}
