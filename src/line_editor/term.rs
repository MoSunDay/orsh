//! Native raw-mode terminal session and ANSI/UTF-8 keyboard escape decoder.

use std::io;
use std::os::fd::RawFd;

use crate::sys::fd::{read_fd_once, write_all_fd};
use crate::sys::signal::take_sigwinch;
use crate::sys::tty::{enable_raw_mode, poll_readable, set_termios, SavedTermios};

/// Decoded terminal keyboard or control event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyEvent {
    Char(char),
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    CtrlLeft,
    CtrlRight,
    AltLeft,
    AltRight,
    Ctrl(char),
    Alt(char),
    CtrlSpace,
    Esc,
    Paste(String),
    Resize,
    Eof,
}

/// Enters raw editing mode and enables bracketed paste (`\x1b[?2004h`).
pub fn enter_raw_session(fd: RawFd) -> io::Result<SavedTermios> {
    let orig = enable_raw_mode(fd)?;
    let _ = write_all_fd(1, b"\x1b[?2004h");
    Ok(orig)
}

/// Restores saved terminal attributes and disables bracketed paste (`\x1b[?2004l`).
pub fn leave_raw_session(fd: RawFd, orig: &SavedTermios) {
    let _ = write_all_fd(1, b"\x1b[?2004l");
    let _ = set_termios(fd, orig);
}

/// Reads the next decoded `KeyEvent` from `fd`, buffering multi-byte escapes cleanly.
pub fn read_key_event(fd: RawFd, pending: &mut Vec<u8>) -> io::Result<KeyEvent> {
    loop {
        if take_sigwinch() {
            return Ok(KeyEvent::Resize);
        }
        if let Some((ev, consumed)) = parse_key_event(pending, false) {
            pending.drain(0..consumed);
            return Ok(ev);
        }
        // If `pending` starts with ESC and might be a lone Esc key, wait briefly (25ms) for follow-up bytes.
        if pending.first() == Some(&0x1B) && !poll_readable(fd, 25)? {
            if let Some((ev, consumed)) = parse_key_event(pending, true) {
                pending.drain(0..consumed);
                return Ok(ev);
            }
        }
        let mut buf = [0u8; 64];
        match read_fd_once(fd, &mut buf) {
            Ok(0) => {
                if !pending.is_empty() {
                    if let Some((ev, consumed)) = parse_key_event(pending, true) {
                        pending.drain(0..consumed);
                        return Ok(ev);
                    }
                }
                return Ok(KeyEvent::Eof);
            }
            Ok(n) => pending.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                if take_sigwinch() {
                    return Ok(KeyEvent::Resize);
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// Pure function decoding one `KeyEvent` from the front of `buf`.
/// Returns `None` if more bytes are needed (unless `flush_esc` forces lone ESC emission).
pub fn parse_key_event(buf: &[u8], flush_esc: bool) -> Option<(KeyEvent, usize)> {
    let &b0 = buf.first()?;
    match b0 {
        0x00 => Some((KeyEvent::CtrlSpace, 1)),
        0x0D | 0x0A => Some((KeyEvent::Enter, 1)),
        0x09 => Some((KeyEvent::Tab, 1)),
        0x7F | 0x08 => Some((KeyEvent::Backspace, 1)),
        0x01..=0x1A => {
            let ch = (b'a' + (b0 - 1)) as char;
            Some((KeyEvent::Ctrl(ch), 1))
        }
        0x1F => Some((KeyEvent::Ctrl('_'), 1)),
        0x1B => parse_escape_seq(buf, flush_esc),
        _ => parse_utf8_char(buf),
    }
}

fn parse_escape_seq(buf: &[u8], flush_esc: bool) -> Option<(KeyEvent, usize)> {
    if buf.len() == 1 {
        return flush_esc.then_some((KeyEvent::Esc, 1));
    }
    match buf[1] {
        b'[' => parse_csi(buf),
        b'O' => {
            if buf.len() < 3 {
                return flush_esc.then_some((KeyEvent::Esc, 1));
            }
            let ev = match buf[2] {
                b'A' => KeyEvent::Up,
                b'B' => KeyEvent::Down,
                b'C' => KeyEvent::Right,
                b'D' => KeyEvent::Left,
                b'H' => KeyEvent::Home,
                b'F' => KeyEvent::End,
                _ => KeyEvent::Esc,
            };
            Some((ev, 3))
        }
        0x7F | 0x08 => Some((KeyEvent::Alt('\x7f'), 2)),
        0x1B => Some((KeyEvent::Esc, 1)),
        c if (0x20..0x7F).contains(&c) => {
            Some((KeyEvent::Alt((c as char).to_ascii_lowercase()), 2))
        }
        _ => Some((KeyEvent::Esc, 1)),
    }
}

fn parse_csi(buf: &[u8]) -> Option<(KeyEvent, usize)> {
    // Bracketed paste start `\x1b[200~ ... \x1b[201~`
    if buf.starts_with(b"\x1b[200~") {
        let rest = &buf[6..];
        let end_pos = rest.windows(6).position(|w| w == b"\x1b[201~")?;
        let pasted = String::from_utf8_lossy(&rest[..end_pos]).into_owned();
        return Some((KeyEvent::Paste(pasted), 6 + end_pos + 6));
    }

    // Find CSI final byte in 0x40..=0x7E
    let mut end = 2;
    while end < buf.len() && !(0x40..=0x7E).contains(&buf[end]) {
        end += 1;
    }
    if end >= buf.len() {
        return None;
    }
    let final_b = buf[end];
    let params = &buf[2..end];
    let consumed = end + 1;

    let ev = match (params, final_b) {
        (b"", b'A') => KeyEvent::Up,
        (b"", b'B') => KeyEvent::Down,
        (b"", b'C') => KeyEvent::Right,
        (b"", b'D') => KeyEvent::Left,
        (b"", b'H') => KeyEvent::Home,
        (b"", b'F') => KeyEvent::End,
        (b"", b'Z') => KeyEvent::BackTab,
        (b"1", b'~') | (b"7", b'~') => KeyEvent::Home,
        (b"4", b'~') | (b"8", b'~') => KeyEvent::End,
        (b"3", b'~') => KeyEvent::Delete,
        (b"1;5", b'C') => KeyEvent::CtrlRight,
        (b"1;5", b'D') => KeyEvent::CtrlLeft,
        (b"1;3", b'C') => KeyEvent::AltRight,
        (b"1;3", b'D') => KeyEvent::AltLeft,
        _ => KeyEvent::Esc,
    };
    Some((ev, consumed))
}

fn parse_utf8_char(buf: &[u8]) -> Option<(KeyEvent, usize)> {
    let b0 = buf[0];
    let expected_len = if b0 < 0x80 {
        1
    } else if (b0 & 0xE0) == 0xC0 {
        2
    } else if (b0 & 0xF0) == 0xE0 {
        3
    } else if (b0 & 0xF8) == 0xF0 {
        4
    } else {
        return Some((KeyEvent::Char('\u{FFFD}'), 1));
    };
    if buf.len() < expected_len {
        return None;
    }
    match std::str::from_utf8(&buf[..expected_len]) {
        Ok(s) => s.chars().next().map(|c| (KeyEvent::Char(c), expected_len)),
        Err(_) => Some((KeyEvent::Char('\u{FFFD}'), 1)),
    }
}

/// Formats a `KeyEvent` into Zsh `bindkey` string form (e.g. `^g`, `^r`, `\ec`) for custom widget lookup.
pub fn key_to_bindkey_str(ev: &KeyEvent) -> Option<String> {
    match ev {
        KeyEvent::Ctrl(c) => Some(format!("^{c}")),
        KeyEvent::Alt(c) => Some(format!("\\e{c}")),
        _ => None,
    }
}
