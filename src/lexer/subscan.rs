//! Balanced sub-expression scanners for quotes, `$()`/`$(( ))`/`${}`, backticks, and extglob.

use crate::lexer::token::{IncompleteReason, LexError};

/// Attempts to scan `(( expr ))`. Returns `Ok(None)` if it is actually nested subshells `( (...) )`.
pub fn try_scan_arith_cmd(
    src: &str,
    start_pos: usize,
    start_line: usize,
) -> Result<Option<(String, usize, usize)>, LexError> {
    let bytes = src.as_bytes();
    let mut p = start_pos + 2;
    let mut ln = start_line;
    let mut depth: usize = 0;
    let start = p;
    while p < bytes.len() {
        match bytes[p] {
            b'\'' => {
                p += 1;
                while p < bytes.len() && bytes[p] != b'\'' {
                    if bytes[p] == b'\n' {
                        ln += 1;
                    }
                    p += 1;
                }
                if p >= bytes.len() {
                    return Err(LexError::Incomplete(IncompleteReason::SingleQuote));
                }
                p += 1;
            }
            b'"' => {
                let (np, nln) = scan_double_quoted(bytes, p, ln)?;
                p = np;
                ln = nln;
            }
            b'\\' if p + 1 < bytes.len() => {
                if bytes[p + 1] == b'\n' {
                    ln += 1;
                }
                p += 2;
            }
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                if depth == 0 {
                    if bytes.get(p + 1) == Some(&b')') {
                        return Ok(Some((src[start..p].to_owned(), p + 2, ln)));
                    }
                    return Ok(None);
                }
                depth -= 1;
                p += 1;
            }
            b'\n' => {
                ln += 1;
                p += 1;
            }
            _ => p += 1,
        }
    }
    Err(LexError::Incomplete(IncompleteReason::ArithExpr))
}

pub fn scan_double_quoted(
    bytes: &[u8],
    start: usize,
    mut line: usize,
) -> Result<(usize, usize), LexError> {
    let mut p = start + 1;
    while p < bytes.len() {
        match bytes[p] {
            b'"' => return Ok((p + 1, line)),
            b'\\' => {
                if p + 1 >= bytes.len() {
                    return Err(LexError::Incomplete(IncompleteReason::DoubleQuote));
                }
                if bytes[p + 1] == b'\n' {
                    line += 1;
                }
                p += 2;
            }
            b'`' => {
                let (np, nln) = scan_backtick(bytes, p, line)?;
                p = np;
                line = nln;
            }
            b'$' if matches!(bytes.get(p + 1), Some(b'(') | Some(b'{')) => {
                let (np, nln) = scan_dollar_expr(bytes, p, line)?;
                p = np;
                line = nln;
            }
            b'\n' => {
                line += 1;
                p += 1;
            }
            _ => p += 1,
        }
    }
    Err(LexError::Incomplete(IncompleteReason::DoubleQuote))
}

pub fn scan_backtick(
    bytes: &[u8],
    start: usize,
    mut line: usize,
) -> Result<(usize, usize), LexError> {
    let mut p = start + 1;
    while p < bytes.len() {
        match bytes[p] {
            b'`' => return Ok((p + 1, line)),
            b'\\' => {
                if p + 1 >= bytes.len() {
                    return Err(LexError::Incomplete(IncompleteReason::Backtick));
                }
                if bytes[p + 1] == b'\n' {
                    line += 1;
                }
                p += 2;
            }
            b'\n' => {
                line += 1;
                p += 1;
            }
            _ => p += 1,
        }
    }
    Err(LexError::Incomplete(IncompleteReason::Backtick))
}

pub fn scan_dollar_expr(
    bytes: &[u8],
    start: usize,
    mut line: usize,
) -> Result<(usize, usize), LexError> {
    match bytes.get(start + 1) {
        Some(b'\'') => {
            let mut p = start + 2;
            while p < bytes.len() {
                match bytes[p] {
                    b'\'' => return Ok((p + 1, line)),
                    b'\\' => {
                        if p + 1 >= bytes.len() {
                            return Err(LexError::Incomplete(IncompleteReason::AnsiCQuote));
                        }
                        if bytes[p + 1] == b'\n' {
                            line += 1;
                        }
                        p += 2;
                    }
                    b'\n' => {
                        line += 1;
                        p += 1;
                    }
                    _ => p += 1,
                }
            }
            Err(LexError::Incomplete(IncompleteReason::AnsiCQuote))
        }
        Some(b'"') => scan_double_quoted(bytes, start + 1, line),
        Some(b'{') => scan_param_brace(bytes, start + 1, line),
        Some(b'(') => {
            if bytes.get(start + 2) == Some(&b'(') {
                scan_arith_subst(bytes, start + 3, line)
            } else {
                scan_balanced_parens(bytes, start + 1, line, false)
            }
        }
        _ => Ok((start + 1, line)),
    }
}

pub fn scan_param_brace(
    bytes: &[u8],
    start: usize,
    mut line: usize,
) -> Result<(usize, usize), LexError> {
    let mut p = start + 1;
    let mut depth: usize = 1;
    while p < bytes.len() {
        match bytes[p] {
            b'}' => {
                depth -= 1;
                p += 1;
                if depth == 0 {
                    return Ok((p, line));
                }
            }
            b'{' => {
                depth += 1;
                p += 1;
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
            b'\\' if p + 1 < bytes.len() => {
                if bytes[p + 1] == b'\n' {
                    line += 1;
                }
                p += 2;
            }
            b'$' if matches!(bytes.get(p + 1), Some(b'(') | Some(b'{') | Some(b'\'')) => {
                let (np, nln) = scan_dollar_expr(bytes, p, line)?;
                p = np;
                line = nln;
            }
            b'\n' => {
                line += 1;
                p += 1;
            }
            _ => p += 1,
        }
    }
    Err(LexError::Incomplete(IncompleteReason::ParamBrace))
}

pub fn scan_arith_subst(
    bytes: &[u8],
    start: usize,
    mut line: usize,
) -> Result<(usize, usize), LexError> {
    let mut p = start;
    let mut depth: usize = 0;
    while p < bytes.len() {
        match bytes[p] {
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                if depth == 0 && bytes.get(p + 1) == Some(&b')') {
                    return Ok((p + 2, line));
                }
                depth = depth.saturating_sub(1);
                p += 1;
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
            b'\n' => {
                line += 1;
                p += 1;
            }
            _ => p += 1,
        }
    }
    Err(LexError::Incomplete(IncompleteReason::ArithExpr))
}

pub fn scan_balanced_parens(
    bytes: &[u8],
    open_paren_pos: usize,
    mut line: usize,
    is_proc_subst: bool,
) -> Result<(usize, usize), LexError> {
    let mut p = open_paren_pos + 1;
    let mut depth: usize = 1;
    let mut in_case_depth = false;
    while p < bytes.len() {
        match bytes[p] {
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                if in_case_depth && depth == 1 {
                    in_case_depth = false;
                    p += 1;
                    continue;
                }
                depth -= 1;
                p += 1;
                if depth == 0 {
                    return Ok((p, line));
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
            b'\\' if p + 1 < bytes.len() => {
                if bytes[p + 1] == b'\n' {
                    line += 1;
                }
                p += 2;
            }
            b'#' if p == open_paren_pos + 1
                || matches!(bytes[p - 1], b' ' | b'\t' | b'\n' | b';') =>
            {
                while p < bytes.len() && bytes[p] != b'\n' {
                    p += 1;
                }
            }
            b'\n' => {
                line += 1;
                p += 1;
            }
            _ => {
                if bytes[p..].starts_with(b"case")
                    && matches!(bytes.get(p + 4), Some(b' ' | b'\t' | b'\n'))
                    && (p == open_paren_pos + 1
                        || matches!(bytes[p - 1], b' ' | b'\t' | b'\n' | b';' | b'('))
                {
                    in_case_depth = true;
                } else if bytes[p..].starts_with(b"esac")
                    && !matches!(
                        bytes.get(p + 4),
                        Some(c) if c.is_ascii_alphanumeric() || *c == b'_'
                    )
                {
                    in_case_depth = false;
                }
                p += 1;
            }
        }
    }
    Err(LexError::Incomplete(if is_proc_subst {
        IncompleteReason::ProcSubst
    } else {
        IncompleteReason::CommandSubst
    }))
}
