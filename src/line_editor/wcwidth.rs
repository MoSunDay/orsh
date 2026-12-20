//! Compact zero-dependency Unicode display width (`wcwidth`) and ANSI escape stripping.

/// Returns terminal column width of a Unicode scalar value (0, 1, or 2).
pub fn char_display_width(c: char) -> usize {
    let cp = c as u32;
    if cp == 0 {
        return 0;
    }
    // ASCII printable fast path
    if (0x20..0x7F).contains(&cp) {
        return 1;
    }
    // Control chars
    if cp < 0x20 || (0x7F..0xA0).contains(&cp) {
        return 0;
    }
    // Combining diacritical marks & zero-width joiners/variation selectors
    if is_combining(cp) {
        return 0;
    }
    // East Asian Wide / Fullwidth / CJK / Emoji ranges
    if is_wide(cp) {
        return 2;
    }
    1
}

/// Computes visible terminal column width of a plain string (no ANSI escapes).
pub fn str_display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

/// Computes visible terminal column width ignoring ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...\x07`) escapes.
pub fn visible_width_ansi(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut width = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1B {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            if i < bytes.len() && bytes[i] == b']' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1B && bytes.get(i + 1) == Some(&b'\\') {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        width += char_display_width(ch);
        i += ch.len_utf8();
    }
    width
}

/// Returns the visible column width of the final line of a possibly multi-line ANSI string.
pub fn last_line_visible_width(s: &str) -> usize {
    let last = s.rsplit('\n').next().unwrap_or(s);
    let last = last.rsplit('\r').next().unwrap_or(last);
    visible_width_ansi(last)
}

fn is_combining(cp: u32) -> bool {
    matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    )
}

fn is_wide(cp: u32) -> bool {
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}
