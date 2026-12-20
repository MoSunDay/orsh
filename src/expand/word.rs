//! Word-to-pieces scanner handling quotes, backslash escapes, `$` parameter/arith/cmd/ANSI-C
//! expansions, backticks, and `<(...)`/`>(...)` process substitution.

use crate::arith::eval_arith;
use crate::expand::param::{expand_braced_param, ParamResult};
use crate::expand::split::{decode_ansi_c, Piece};
use crate::expand::{expand_word_nosplit, ExpandCallbacks};
use crate::lexer::subscan::{
    scan_backtick, scan_balanced_parens, scan_param_brace, try_scan_arith_subst,
};
use crate::state::ShellState;

pub(crate) fn expand_word_to_pieces(
    word: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<Vec<Piece>, String> {
    let bytes = word.as_bytes();
    let mut i = 0;
    let mut pieces = Vec::new();

    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                pieces.push(Piece::Text {
                    text: word[start..i].to_owned(),
                    quoted: true,
                });
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'"' => {
                i = expand_double_quoted(word, i, state, cb, &mut pieces)?;
            }
            b'\\' => {
                i += 1;
                if i < bytes.len() {
                    let ch = word[i..].chars().next().unwrap();
                    pieces.push(Piece::Text {
                        text: ch.to_string(),
                        quoted: true,
                    });
                    i += ch.len_utf8();
                } else if pieces.is_empty() {
                    pieces.push(Piece::Text {
                        text: String::new(),
                        quoted: true,
                    });
                }
            }
            b'<' | b'>' if bytes.get(i + 1) == Some(&b'(') => {
                let is_input = bytes[i] == b'<';
                let end = scan_balanced_parens(bytes, i + 1, 1, true)
                    .map(|(e, _)| e)
                    .map_err(|e| e.to_string())?;
                let inner = &word[i + 2..end - 1];
                let fd_path = (cb.proc_subst)(state, inner, is_input)?;
                pieces.push(Piece::Text {
                    text: fd_path,
                    quoted: true,
                });
                i = end;
            }
            b'`' => {
                let end = scan_backtick(bytes, i, 1)
                    .map(|(e, _)| e)
                    .map_err(|e| e.to_string())?;
                let inner = unescape_backtick(&word[i + 1..end - 1]);
                let out = (cb.cmd_subst)(state, &inner)?;
                pieces.push(Piece::Text {
                    text: out,
                    quoted: false,
                });
                i = end;
            }
            b'$' => {
                i = expand_dollar(word, i, false, state, cb, &mut pieces)?;
            }
            _ => {
                let start = i;
                while i < bytes.len()
                    && !matches!(bytes[i], b'\'' | b'"' | b'\\' | b'$' | b'`')
                    && !(matches!(bytes[i], b'<' | b'>') && bytes.get(i + 1) == Some(&b'('))
                {
                    let ch = word[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
                pieces.push(Piece::Text {
                    text: word[start..i].to_owned(),
                    quoted: false,
                });
            }
        }
    }
    Ok(pieces)
}

pub(crate) fn expand_double_quoted(
    word: &str,
    start: usize,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
    pieces: &mut Vec<Piece>,
) -> Result<usize, String> {
    let bytes = word.as_bytes();
    let mut i = start + 1;
    let before_len = pieces.len();
    let mut saw_empty_at_expansion = false;

    while i < bytes.len() && bytes[i] != b'"' {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                let next = bytes[i + 1];
                if next == b'\n' {
                    i += 2;
                } else if matches!(next, b'"' | b'\\' | b'$' | b'`') {
                    pieces.push(Piece::Text {
                        text: (next as char).to_string(),
                        quoted: true,
                    });
                    i += 2;
                } else {
                    pieces.push(Piece::Text {
                        text: "\\".to_owned(),
                        quoted: true,
                    });
                    i += 1;
                }
            }
            b'`' => {
                let end = scan_backtick(bytes, i, 1)
                    .map(|(e, _)| e)
                    .map_err(|e| e.to_string())?;
                let inner = unescape_backtick(&word[i + 1..end - 1]);
                let out = (cb.cmd_subst)(state, &inner)?;
                pieces.push(Piece::Text {
                    text: out,
                    quoted: true,
                });
                i = end;
            }
            b'$' => {
                let pre = pieces.len();
                let is_at = bytes.get(i + 1) == Some(&b'@')
                    || word[i..].starts_with("${@}")
                    || (word[i..].starts_with("${") && word[i..].contains("[@]}"));
                i = expand_dollar(word, i, true, state, cb, pieces)?;
                if is_at && pieces.len() == pre {
                    saw_empty_at_expansion = true;
                }
            }
            _ => {
                let seg_start = i;
                while i < bytes.len() && !matches!(bytes[i], b'"' | b'\\' | b'$' | b'`') {
                    let ch = word[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
                pieces.push(Piece::Text {
                    text: word[seg_start..i].to_owned(),
                    quoted: true,
                });
            }
        }
    }
    if i < bytes.len() && bytes[i] == b'"' {
        i += 1;
    }
    if pieces.len() == before_len && !saw_empty_at_expansion {
        pieces.push(Piece::Text {
            text: String::new(),
            quoted: true,
        });
    }
    Ok(i)
}

pub(crate) fn expand_dollar(
    word: &str,
    pos: usize,
    in_dq: bool,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
    pieces: &mut Vec<Piece>,
) -> Result<usize, String> {
    let bytes = word.as_bytes();
    match bytes.get(pos + 1) {
        Some(b'\'') if !in_dq => {
            let mut i = pos + 2;
            while i < bytes.len() && bytes[i] != b'\'' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let decoded = decode_ansi_c(&word[pos + 2..i]);
            pieces.push(Piece::Text {
                text: decoded,
                quoted: true,
            });
            Ok((i + 1).min(bytes.len()))
        }
        Some(b'"') if !in_dq => expand_double_quoted(word, pos + 1, state, cb, pieces),
        Some(b'(') => {
            if bytes.get(pos + 2) == Some(&b'(') {
                if let Some((end, _)) =
                    try_scan_arith_subst(bytes, pos + 3, 1).map_err(|e| e.to_string())?
                {
                    let inner_raw = &word[pos + 3..end - 2];
                    let inner_exp = expand_word_nosplit(inner_raw, state, cb)?;
                    let val = eval_arith(&inner_exp, state)?;
                    pieces.push(Piece::Text {
                        text: val.to_string(),
                        quoted: in_dq,
                    });
                    return Ok(end);
                }
            }
            let end = scan_balanced_parens(bytes, pos + 1, 1, false)
                .map(|(e, _)| e)
                .map_err(|e| e.to_string())?;
            let inner = &word[pos + 2..end - 1];
            let out = (cb.cmd_subst)(state, inner)?;
            pieces.push(Piece::Text {
                text: out,
                quoted: in_dq,
            });
            Ok(end)
        }
        Some(b'{') => {
            let end = scan_param_brace(bytes, pos + 1, 1, in_dq)
                .map(|(e, _)| e)
                .map_err(|e| e.to_string())?;
            let body = &word[pos + 2..end - 1];
            let res = expand_braced_param(body, in_dq, state, cb)?;
            emit_param_result(res, in_dq, state, pieces);
            Ok(end)
        }
        Some(b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' | b'0'..=b'9') => {
            let name = &word[pos + 1..pos + 2];
            if name == "@" || name == "*" {
                emit_param_result(
                    ParamResult::Array {
                        elems: state.positional().to_vec(),
                        join_with_ifs: name == "*",
                    },
                    in_dq,
                    state,
                    pieces,
                );
            } else {
                let v = state.get_var_str_mut(name).unwrap_or_default();
                pieces.push(Piece::Text {
                    text: v,
                    quoted: in_dq,
                });
            }
            Ok(pos + 2)
        }
        Some(&b) if b.is_ascii_alphabetic() || b == b'_' => {
            let mut i = pos + 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &word[pos + 1..i];
            match state.get_var_str_mut(name) {
                Some(v) => pieces.push(Piece::Text {
                    text: v,
                    quoted: in_dq,
                }),
                None if state.options.nounset => return Err(format!("{name}: unbound variable")),
                None => {}
            }
            Ok(i)
        }
        _ => {
            pieces.push(Piece::Text {
                text: "$".to_owned(),
                quoted: in_dq,
            });
            Ok(pos + 1)
        }
    }
}

fn emit_param_result(res: ParamResult, in_dq: bool, state: &ShellState, pieces: &mut Vec<Piece>) {
    match res {
        ParamResult::Pieces(ps) => {
            pieces.extend(ps);
        }
        ParamResult::Scalar(s) => {
            pieces.push(Piece::Text {
                text: s,
                quoted: in_dq,
            });
        }
        ParamResult::Array {
            elems,
            join_with_ifs,
        } => {
            if elems.is_empty() {
                return;
            }
            if join_with_ifs && in_dq {
                let sep = state
                    .ifs()
                    .chars()
                    .next()
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                pieces.push(Piece::Text {
                    text: elems.join(&sep),
                    quoted: true,
                });
            } else {
                for (idx, elem) in elems.into_iter().enumerate() {
                    if idx > 0 {
                        pieces.push(Piece::Boundary);
                    }
                    pieces.push(Piece::Text {
                        text: elem,
                        quoted: in_dq,
                    });
                }
            }
        }
    }
}

pub(crate) fn unescape_backtick(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                if n == '\n' {
                    continue;
                } else if matches!(n, '$' | '`' | '\\') {
                    out.push(n);
                } else {
                    out.push('\\');
                    out.push(n);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}
