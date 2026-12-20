//! Pre-expansion of associative array subscripts in `(( ... ))` arithmetic commands
//! so keys with quotes, spaces, `]`, or `$(...)` are evaluated safely and once (Bash 5.2).

use crate::arith::{eval, lex_arith};
use crate::exec::exec_expand_nosplit;
use crate::state::ShellState;

/// Evaluates `(( raw_expr ))`, protecting associative-array subscripts from re-tokenization.
pub fn eval_arith_cmd_expr(raw_expr: &str, state: &mut ShellState) -> Result<i64, String> {
    if !raw_expr.contains('[') {
        let expanded = exec_expand_nosplit(raw_expr, state)?;
        return crate::arith::eval_arith(&expanded, state);
    }

    let (rewritten, assoc_keys) = rewrite_assoc_subscripts(raw_expr, state)?;
    let expanded = exec_expand_nosplit(&rewritten, state)?;
    let trimmed = expanded.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let tokens = lex_arith(trimmed)?;
    eval::eval_tokens_with_keys(&tokens, &assoc_keys, state, 0)
}

fn rewrite_assoc_subscripts(
    raw: &str,
    state: &mut ShellState,
) -> Result<(String, Vec<String>), String> {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut keys = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                out.push_str(&raw[start..i]);
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if i < bytes.len() {
                    i += 1;
                }
                out.push_str(&raw[start..i]);
            }
            b'\\' if i + 1 < bytes.len() => {
                out.push_str(&raw[i..i + 2]);
                i += 2;
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let id_start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let ident = &raw[id_start..i];
                if bytes.get(i) == Some(&b'[')
                    && state.scopes.get(ident).is_some_and(|e| e.is_assoc())
                {
                    if let Some(end_bracket) = find_matching_rbracket(bytes, i) {
                        let sub_raw = &raw[i + 1..end_bracket];
                        let expanded_key = exec_expand_nosplit(sub_raw, state)?;
                        let slot = keys.len();
                        keys.push(expanded_key);
                        out.push_str(ident);
                        out.push('[');
                        out.push_str(&slot.to_string());
                        out.push(']');
                        i = end_bracket + 1;
                        continue;
                    }
                }
                out.push_str(ident);
            }
            _ => {
                let ch = raw[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    Ok((out, keys))
}

fn find_matching_rbracket(bytes: &[u8], lbracket: usize) -> Option<usize> {
    let mut p = lbracket + 1;
    let mut depth = 1usize;
    while p < bytes.len() {
        match bytes[p] {
            b'[' => {
                depth += 1;
                p += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(p);
                }
                p += 1;
            }
            b'\'' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'\'' {
                    p += 1;
                }
                p = (p + 1).min(bytes.len());
            }
            b'"' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'"' {
                    p += if bytes[p] == b'\\' && p + 1 < bytes.len() {
                        2
                    } else {
                        1
                    };
                }
                p = (p + 1).min(bytes.len());
            }
            b'\\' if p + 1 < bytes.len() => p += 2,
            _ => p += 1,
        }
    }
    None
}
