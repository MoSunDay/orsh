//! Quote-aware Bash tilde expansion (`~`, `~+`, `~-`, `~N`, `~+N`, `~-N`, `~user`)
//! supporting assignment words, colon-separated RHS values, and `dir_stack` references.

use crate::expand::split::shell_quote;
use crate::state::ShellState;
use crate::sys;

/// Stage 2: Quote-aware Bash tilde expansion.
/// - When `is_assignment` is true, expands unquoted `~` at start and after every unquoted `:`.
/// - When `is_assignment` is false and `!state.options.posix`, also recognizes `ident=rhs` words
///   (e.g. `export PPATH=$XPATH:~/bin`, `make FOO=~/mumble`).
pub fn expand_tilde(word: &str, state: &ShellState, is_assignment: bool) -> String {
    if !word.contains('~') {
        return word.to_owned();
    }
    if is_assignment {
        return expand_tilde_rhs(word, state);
    }
    if word.starts_with('~') {
        return expand_leading_tilde(word, state);
    }
    if !state.options.posix {
        if let Some((lhs, rhs)) = split_unquoted_assign_word(word) {
            if rhs.contains('~') {
                return format!("{lhs}={}", expand_tilde_rhs(rhs, state));
            }
        }
    }
    word.to_owned()
}

fn split_unquoted_assign_word(word: &str) -> Option<(&str, &str)> {
    let bytes = word.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'=') {
        Some((&word[..i], &word[i + 1..]))
    } else {
        None
    }
}

/// Expands unquoted leading `~` and `~` immediately following any unquoted `:` in an assignment RHS.
fn expand_tilde_rhs(rhs: &str, state: &ShellState) -> String {
    let bytes = rhs.as_bytes();
    let mut out = String::with_capacity(rhs.len() + 16);
    let mut seg_start = 0usize;
    let mut i = 0usize;
    let mut in_sq = false;
    let mut in_dq = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
            i += 1;
            continue;
        }
        if in_dq {
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_dq = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'\'' => in_sq = true,
            b'"' => in_dq = true,
            b':' => {
                out.push_str(&expand_leading_tilde(&rhs[seg_start..i], state));
                out.push(':');
                seg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&expand_leading_tilde(&rhs[seg_start..], state));
    out
}

fn expand_leading_tilde(word: &str, state: &ShellState) -> String {
    let Some(rest) = word.strip_prefix('~') else {
        return word.to_owned();
    };
    let slash_pos = rest.find('/').unwrap_or(rest.len());
    let prefix = &rest[..slash_pos];
    let suffix = &rest[slash_pos..];
    if prefix.contains(['\'', '"', '\\']) {
        return word.to_owned();
    }
    match resolve_tilde_prefix(prefix, state) {
        Some(dir) => format!("{}{suffix}", shell_quote(&dir)),
        None => word.to_owned(),
    }
}

fn resolve_tilde_prefix(prefix: &str, state: &ShellState) -> Option<String> {
    match prefix {
        "" => state.get_var_str("HOME"),
        "+" => state.get_var_str("PWD"),
        "-" => state.get_var_str("OLDPWD"),
        s if s.bytes().all(|b| b.is_ascii_digit()) => {
            let idx = s.parse::<usize>().ok()?;
            state.dir_stack.get(idx).cloned()
        }
        s if s.starts_with('+') && s.len() > 1 && s[1..].bytes().all(|b| b.is_ascii_digit()) => {
            let idx = s[1..].parse::<usize>().ok()?;
            state.dir_stack.get(idx).cloned()
        }
        s if s.starts_with('-') && s.len() > 1 && s[1..].bytes().all(|b| b.is_ascii_digit()) => {
            let idx = s[1..].parse::<usize>().ok()?;
            let len = state.dir_stack.len();
            (idx < len).then(|| state.dir_stack[len - 1 - idx].clone())
        }
        user => sys::user_home_dir(user),
    }
}
