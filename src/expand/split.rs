//! Quoted-aware IFS word splitting, ANSI-C `$'...'` decoding, and POSIX shell quoting.

use crate::expand::pathname::escape_glob_chars;

/// Intermediate expanded fragment preserving whether characters were quoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text {
        text: String,
        quoted: bool,
    },
    /// Hard argument boundary generated between elements of `"$@"` or `"${arr[@]}"`.
    Boundary,
}

/// Splits a sequence of `Piece`s according to exact POSIX/Bash `$IFS` rules,
/// returning each resulting word formatted as a glob-ready string (quoted metachars escaped).
pub fn split_and_prepare_glob(pieces: &[Piece], ifs: &str) -> Vec<String> {
    if pieces.is_empty() {
        return Vec::new();
    }

    // Group pieces by hard `Boundary` markers (`"$@"` splits arguments even inside quotes).
    let mut groups: Vec<&[Piece]> = Vec::new();
    let mut start = 0;
    for (idx, p) in pieces.iter().enumerate() {
        if matches!(p, Piece::Boundary) {
            groups.push(&pieces[start..idx]);
            start = idx + 1;
        }
    }
    groups.push(&pieces[start..]);

    let mut result = Vec::new();
    for group in groups {
        split_group(group, ifs, &mut result);
    }
    result
}

fn split_group(group: &[Piece], ifs: &str, out: &mut Vec<String>) {
    let has_quoted = group
        .iter()
        .any(|p| matches!(p, Piece::Text { quoted: true, .. }));
    let ifs_ws: Vec<char> = ifs
        .chars()
        .filter(|c| matches!(c, ' ' | '\t' | '\n'))
        .collect();
    let ifs_non_ws: Vec<char> = ifs
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n'))
        .collect();

    if ifs.is_empty() {
        let mut word = String::new();
        for p in group {
            if let Piece::Text { text, quoted } = p {
                if *quoted {
                    word.push_str(&escape_glob_chars(text));
                } else {
                    word.push_str(text);
                }
            }
        }
        if !word.is_empty() || has_quoted {
            out.push(word);
        }
        return;
    }

    let mut current = String::new();
    let mut current_has_content = false;
    let mut in_ifs_ws = false;
    let mut pending_delim = false;

    for piece in group {
        let Piece::Text { text, quoted } = piece else {
            continue;
        };
        if *quoted {
            if in_ifs_ws || pending_delim {
                if current_has_content || pending_delim {
                    out.push(std::mem::take(&mut current));
                }
                in_ifs_ws = false;
                pending_delim = false;
            }
            current_has_content = true;
            current.push_str(&escape_glob_chars(text));
            continue;
        }
        for ch in text.chars() {
            if ifs_ws.contains(&ch) {
                if current_has_content && !in_ifs_ws {
                    in_ifs_ws = true;
                }
                continue;
            }
            if ifs_non_ws.contains(&ch) {
                if current_has_content || pending_delim {
                    out.push(std::mem::take(&mut current));
                    current_has_content = false;
                } else {
                    // Leading non-whitespace delimiter produces an empty leading field.
                    out.push(String::new());
                }
                in_ifs_ws = false;
                pending_delim = true;
                continue;
            }
            if in_ifs_ws || pending_delim {
                if current_has_content {
                    out.push(std::mem::take(&mut current));
                }
                in_ifs_ws = false;
                pending_delim = false;
            }
            current_has_content = true;
            if ch == '\\' {
                current.push_str("\\\\");
            } else {
                current.push(ch);
            }
        }
    }

    if current_has_content {
        out.push(current);
    } else if has_quoted && out.is_empty() {
        out.push(String::new());
    }
}

/// Decodes ANSI-C `$'...'` escape sequences matching GNU Bash.
pub fn decode_ansi_c(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(esc) = chars.next() else {
            out.push('\\');
            break;
        };
        match esc {
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'e' | 'E' => out.push('\x1b'),
            'f' => out.push('\x0c'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0b'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            '?' => out.push('?'),
            'c' => {
                if let Some(mut ctrl) = chars.next() {
                    if ctrl == '\\' && chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    let b = if ctrl == '?' {
                        0x7F
                    } else {
                        if ctrl.is_ascii_lowercase() {
                            ctrl = ctrl.to_ascii_uppercase();
                        }
                        (ctrl as u32) ^ 0x40
                    };
                    if let Some(ch) = char::from_u32(b & 0xFF) {
                        out.push(ch);
                    }
                }
            }
            'x' => {
                let val = read_hex(&mut chars, 2);
                if let Some(v) = val {
                    out.push(v as u8 as char);
                }
            }
            'u' => {
                if let Some(v) = read_hex(&mut chars, 4).and_then(char::from_u32) {
                    out.push(v);
                }
            }
            'U' => {
                if let Some(v) = read_hex(&mut chars, 8).and_then(char::from_u32) {
                    out.push(v);
                }
            }
            '0'..='7' => {
                let mut val = (esc as u32) - ('0' as u32);
                for _ in 0..2 {
                    if let Some(&d) = chars.peek() {
                        if ('0'..='7').contains(&d) {
                            chars.next();
                            val = val * 8 + ((d as u32) - ('0' as u32));
                        } else {
                            break;
                        }
                    }
                }
                out.push((val & 0xFF) as u8 as char);
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

fn read_hex(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    max_digits: usize,
) -> Option<u32> {
    let mut val = 0u32;
    let mut count = 0;
    while count < max_digits {
        let Some(&c) = chars.peek() else { break };
        let Some(d) = c.to_digit(16) else { break };
        chars.next();
        val = val * 16 + d;
        count += 1;
    }
    (count > 0).then_some(val)
}

/// Formats `s` for `printf %q` matching Bash backslash-quoting (empty -> `''`, ctrl -> `$'...'`).
pub fn printf_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_owned();
    }
    if s.chars().any(|c| c.is_control()) {
        return shell_quote(s);
    }
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '.' | '-' | '+' | ',' | '@' | ':') {
            out.push(c);
        } else {
            out.push('\\');
            out.push(c);
        }
    }
    out
}

/// Formats `s` for `set` variable listing matching Bash/POSIX quoting (`\'` for `'`, unquoted safe words).
pub fn set_quote(s: &str) -> String {
    if s == "'" {
        return "\\'".to_owned();
    }
    if !s.is_empty()
        && !s.starts_with('#')
        && !s.starts_with('~')
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'/' | b'.' | b'-' | b'+' | b'=' | b':' | b',' | b'@' | b'%' | b'#'
                )
        })
    {
        return s.to_owned();
    }
    shell_quote(s)
}

/// Formats `s` as a reusable single-quoted or `$'...'` Bash literal (used by `${var@Q}` and fzf).
pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_owned();
    }
    if s.chars().any(|c| c.is_control()) {
        let mut out = String::from("$'");
        for c in s.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\'' => out.push_str("\\'"),
                '\\' => out.push_str("\\\\"),
                c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('\'');
        return out;
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}
