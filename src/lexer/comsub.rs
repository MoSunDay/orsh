//! Balanced scanner for command substitution `$(...)` and process substitution `<(...)`/`>(...)`,
//! handling nested `case ... esac`, nested quotes/expansions, and embedded here-documents.

use crate::lexer::heredoc::parse_heredoc_delimiter;
use crate::lexer::subscan::{scan_backtick, scan_dollar_expr, scan_double_quoted};
use crate::lexer::token::{IncompleteReason, LexError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CasePhase {
    Header,
    Pattern { has_lparen: bool },
    Body,
}

/// Scans from `(` at `open_paren_pos` to its matching `)` respecting Bash syntax rules.
pub fn scan_balanced_parens(
    bytes: &[u8],
    open_paren_pos: usize,
    mut line: usize,
    is_proc_subst: bool,
) -> Result<(usize, usize), LexError> {
    let mut p = open_paren_pos + 1;
    let mut depth: usize = 1;
    let mut case_stack: Vec<CasePhase> = Vec::new();
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();

    while p < bytes.len() {
        match bytes[p] {
            b'(' => {
                if let Some(CasePhase::Pattern { has_lparen }) = case_stack.last_mut() {
                    if !*has_lparen && depth == 1 {
                        *has_lparen = true;
                    }
                }
                depth += 1;
                p += 1;
            }
            b')' => {
                if let Some(CasePhase::Pattern { has_lparen }) = case_stack.last().copied() {
                    if !has_lparen && depth == 1 {
                        *case_stack.last_mut().unwrap() = CasePhase::Body;
                        p += 1;
                        continue;
                    }
                    if has_lparen && depth == 2 {
                        *case_stack.last_mut().unwrap() = CasePhase::Body;
                    }
                }
                depth -= 1;
                p += 1;
                if depth == 0 {
                    return Ok((p, line));
                }
            }
            b';' => {
                if matches!(case_stack.last(), Some(CasePhase::Body))
                    && (bytes.get(p + 1) == Some(&b';') || bytes.get(p + 1) == Some(&b'&'))
                {
                    let adv = if bytes.get(p + 1) == Some(&b';') && bytes.get(p + 2) == Some(&b'&')
                    {
                        3
                    } else {
                        2
                    };
                    *case_stack.last_mut().unwrap() = CasePhase::Pattern { has_lparen: false };
                    p += adv;
                } else {
                    p += 1;
                }
            }
            b'<' if bytes.get(p + 1) == Some(&b'<') && bytes.get(p + 2) == Some(&b'<') => {
                p += 3;
            }
            b'<' if bytes.get(p + 1) == Some(&b'<') => {
                let strip_tabs = bytes.get(p + 2) == Some(&b'-');
                p += if strip_tabs { 3 } else { 2 };
                while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                    p += 1;
                }
                let (delim_raw, next_p) = read_heredoc_delim_word(bytes, p);
                p = next_p;
                if !delim_raw.is_empty() {
                    let (delim, _) = parse_heredoc_delimiter(&delim_raw);
                    pending_heredocs.push((delim, strip_tabs));
                }
            }
            b'\'' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'\'' {
                    if bytes[p] == b'\n' {
                        line += 1;
                    }
                    p += 1;
                }
                if p >= bytes.len() {
                    return Err(LexError::Incomplete(IncompleteReason::SingleQuote));
                }
                p += 1;
            }
            b'"' => {
                let (np, nln) = scan_double_quoted(bytes, p, line)?;
                p = np;
                line = nln;
            }
            b'`' => {
                let (np, nln) = scan_backtick(bytes, p, line)?;
                p = np;
                line = nln;
            }
            b'$' if matches!(
                bytes.get(p + 1),
                Some(b'(') | Some(b'{') | Some(b'\'') | Some(b'"')
            ) =>
            {
                let (np, nln) = scan_dollar_expr(bytes, p, line, false)?;
                p = np;
                line = nln;
            }
            b'\\' if p + 1 < bytes.len() => {
                if bytes[p + 1] == b'\n' {
                    line += 1;
                }
                p += 2;
            }
            b'#' if p == open_paren_pos + 1
                || matches!(bytes[p - 1], b' ' | b'\t' | b'\n' | b';' | b'(') =>
            {
                while p < bytes.len() && bytes[p] != b'\n' {
                    p += 1;
                }
            }
            b'\n' => {
                line += 1;
                p += 1;
                if !pending_heredocs.is_empty() {
                    if let Some((end_p, end_ln)) = consume_comsub_heredocs(
                        bytes,
                        &mut p,
                        &mut line,
                        &mut pending_heredocs,
                        depth,
                    ) {
                        return Ok((end_p, end_ln));
                    }
                }
            }
            _ => {
                if is_keyword_at(bytes, p, open_paren_pos + 1, b"case") {
                    case_stack.push(CasePhase::Header);
                    p += 4;
                } else if matches!(case_stack.last(), Some(CasePhase::Header))
                    && is_keyword_at(bytes, p, open_paren_pos + 1, b"in")
                {
                    *case_stack.last_mut().unwrap() = CasePhase::Pattern { has_lparen: false };
                    p += 2;
                } else if !case_stack.is_empty()
                    && is_keyword_at(bytes, p, open_paren_pos + 1, b"esac")
                {
                    case_stack.pop();
                    p += 4;
                } else {
                    p += 1;
                }
            }
        }
    }
    Err(LexError::Incomplete(if is_proc_subst {
        IncompleteReason::ProcSubst
    } else {
        IncompleteReason::CommandSubst
    }))
}

fn is_keyword_at(bytes: &[u8], pos: usize, start_bound: usize, kw: &[u8]) -> bool {
    if !bytes[pos..].starts_with(kw) {
        return false;
    }
    let prev_ok = pos == start_bound || !is_word_char(bytes[pos - 1]);
    let next_ok = bytes.get(pos + kw.len()).is_none_or(|&b| !is_word_char(b));
    prev_ok && next_ok
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn read_heredoc_delim_word(bytes: &[u8], mut p: usize) -> (String, usize) {
    let start = p;
    while p < bytes.len() {
        match bytes[p] {
            b' ' | b'\t' | b'\n' | b'\r' | b';' | b'|' | b'&' | b')' | b'<' | b'>' => break,
            b'\\' if p + 1 < bytes.len() => p += 2,
            b'\'' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'\'' {
                    p += 1;
                }
                if p < bytes.len() {
                    p += 1;
                }
            }
            b'"' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'"' {
                    if bytes[p] == b'\\' && p + 1 < bytes.len() {
                        p += 2;
                    } else {
                        p += 1;
                    }
                }
                if p < bytes.len() {
                    p += 1;
                }
            }
            _ => p += 1,
        }
    }
    (String::from_utf8_lossy(&bytes[start..p]).into_owned(), p)
}

/// Consumes heredoc bodies inside `$(...)`. Returns `Some((end_p, end_line))` if a delimiter
/// line also closes the enclosing `$(...)` (e.g. `EOF)` or `EOF )` or `))`).
fn consume_comsub_heredocs(
    bytes: &[u8],
    p: &mut usize,
    line: &mut usize,
    pending: &mut Vec<(String, bool)>,
    depth: usize,
) -> Option<(usize, usize)> {
    let items = std::mem::take(pending);
    for (delim, strip_tabs) in items {
        while *p < bytes.len() {
            let line_start = *p;
            let mut end = line_start;
            while end < bytes.len() && bytes[end] != b'\n' {
                end += 1;
            }
            let raw = std::str::from_utf8(&bytes[line_start..end]).unwrap_or("");
            let cmp = raw.strip_suffix('\r').unwrap_or(raw);
            let stripped = if strip_tabs {
                cmp.trim_start_matches('\t')
            } else {
                cmp
            };
            if stripped == delim {
                *p = if end < bytes.len() {
                    *line += 1;
                    end + 1
                } else {
                    end
                };
                break;
            }
            if depth == 1 {
                if let Some(after_delim) = stripped.strip_prefix(&delim) {
                    let ws_len = after_delim
                        .bytes()
                        .take_while(|&b| b == b' ' || b == b'\t')
                        .count();
                    if after_delim.as_bytes().get(ws_len) == Some(&b')') {
                        let tab_len = cmp.len() - stripped.len();
                        let rparen_end = line_start + tab_len + delim.len() + ws_len + 1;
                        return Some((rparen_end, *line));
                    }
                }
            }
            *p = if end < bytes.len() {
                *line += 1;
                end + 1
            } else {
                end
            };
        }
    }
    None
}
