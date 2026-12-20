//! Parameter transformation helpers: substring slicing, case modification, `@Q/@U/@u/@L/@A`,
//! and array element/key extraction for Bash `${...}` expansion.

use crate::arith::eval_arith;
use crate::expand::glob::glob_match;
use crate::expand::param::ParamResult;
use crate::expand::{expand_param_word_pieces, pieces_to_string, ExpandCallbacks};
pub use crate::state::dynvars::transform_op;
use crate::state::ShellState;

/// Applies `${var:offset}` or `${var:offset:length}` on a scalar string (character-based, negative offsets).
pub fn slice_string(s: &str, offset: i64, length: Option<i64>) -> Result<String, String> {
    let chars: Vec<char> = s.chars().collect();
    let total = chars.len() as i64;
    let start = if offset < 0 { total + offset } else { offset };
    if start < 0 || start >= total {
        return Ok(String::new());
    }
    let start_u = start as usize;
    let end_u = match length {
        None => chars.len(),
        Some(len) if len >= 0 => (start_u + len as usize).min(chars.len()),
        Some(neg_len) => {
            let end = total + neg_len;
            if end < start {
                return Err(format!("{neg_len}: substring expression < 0"));
            }
            (end as usize).min(chars.len())
        }
    };
    Ok(chars[start_u..end_u].iter().collect())
}

/// Applies `${arr[@]:offset:length}` on a list of elements.
pub fn slice_elements(
    elems: &[String],
    offset: i64,
    length: Option<i64>,
) -> Result<Vec<String>, String> {
    let total = elems.len() as i64;
    let start = if offset < 0 { total + offset } else { offset };
    if start < 0 || start >= total {
        return Ok(Vec::new());
    }
    let start_u = start as usize;
    let end_u = match length {
        None => elems.len(),
        Some(len) if len >= 0 => (start_u + len as usize).min(elems.len()),
        Some(neg) => return Err(format!("{neg}: substring expression < 0")),
    };
    Ok(elems[start_u..end_u].to_vec())
}

/// Applies Bash case modification (`^`, `^^`, `,`, `,,`) with optional single-char glob pattern.
pub fn modify_case(s: &str, pat: &str, upper: bool, all: bool) -> String {
    let eff_pat = if pat.is_empty() { "?" } else { pat };
    let mut out = String::with_capacity(s.len());
    let mut done_first = false;
    for ch in s.chars() {
        let should = if all { true } else { !done_first };
        done_first = true;
        if should {
            let mut buf = [0u8; 4];
            let cs = ch.encode_utf8(&mut buf);
            if glob_match(eff_pat, cs, false, false) {
                if upper {
                    for uc in ch.to_uppercase() {
                        out.push(uc);
                    }
                } else {
                    for lc in ch.to_lowercase() {
                        out.push(lc);
                    }
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

/// Resolves `${name[sub]}` element list or scalar value, handling special arrays (`PIPESTATUS`, `FUNCNAME`, `BASH_REMATCH`).
pub enum ParamLookup {
    Scalar(Option<String>),
    Array {
        elems: Vec<String>,
        join_with_ifs: bool,
    },
}

pub fn lookup_param(
    name: &str,
    subscript: Option<&str>,
    state: &mut ShellState,
) -> Result<ParamLookup, String> {
    if name == "@" && subscript.is_none() {
        return Ok(ParamLookup::Array {
            elems: state.positional().to_vec(),
            join_with_ifs: false,
        });
    }
    if name == "*" && subscript.is_none() {
        return Ok(ParamLookup::Array {
            elems: state.positional().to_vec(),
            join_with_ifs: true,
        });
    }

    // Special arrays
    if let Some(sub) = subscript {
        if let Some(special) = lookup_special_array(name, sub, state)? {
            return Ok(special);
        }
        if sub == "@" || sub == "*" {
            let elems = state
                .scopes
                .get(name)
                .map(|e| e.all_elements())
                .unwrap_or_default();
            return Ok(ParamLookup::Array {
                elems,
                join_with_ifs: sub == "*",
            });
        }
        let is_assoc = state.scopes.get(name).is_some_and(|e| e.is_assoc());
        if is_assoc {
            let val = state
                .scopes
                .get(name)
                .and_then(|e| e.get_assoc(sub))
                .map(str::to_owned);
            return Ok(ParamLookup::Scalar(val));
        }
        let idx = eval_arith(sub, state)?;
        let val = state
            .scopes
            .get(name)
            .and_then(|e| e.get_indexed(idx))
            .map(|c| c.into_owned());
        return Ok(ParamLookup::Scalar(val));
    }

    Ok(ParamLookup::Scalar(state.get_var_str_mut(name)))
}

fn lookup_special_array(
    name: &str,
    sub: &str,
    state: &mut ShellState,
) -> Result<Option<ParamLookup>, String> {
    let vec_opt: Option<Vec<String>> = match name {
        "PIPESTATUS" => Some(state.pipestatus.iter().map(|c| c.to_string()).collect()),
        "FUNCNAME" => Some(state.func_names.iter().rev().cloned().collect()),
        "BASH_REMATCH" => Some(state.bash_rematch.clone()),
        "DIRSTACK" => Some(state.dir_stack.clone()),
        "BASH_SOURCE" => Some(state.bash_source.iter().rev().cloned().collect()),
        "BASH_LINENO" => Some(
            state
                .bash_lineno
                .iter()
                .rev()
                .map(|n| n.to_string())
                .collect(),
        ),
        _ => None,
    };
    let Some(items) = vec_opt else {
        return Ok(None);
    };
    if sub == "@" || sub == "*" {
        return Ok(Some(ParamLookup::Array {
            elems: items,
            join_with_ifs: sub == "*",
        }));
    }
    let idx = eval_arith(sub, state)?;
    let val = if idx < 0 {
        let pos = items.len() as i64 + idx;
        (pos >= 0).then(|| items[pos as usize].clone())
    } else {
        items.get(idx as usize).cloned()
    };
    Ok(Some(ParamLookup::Scalar(val)))
}

/// Splits `${var:offset:length}` expression at unnested `:`.
pub fn split_slice_args(rest: &str) -> (&str, Option<&str>) {
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => return (&rest[..i], Some(&rest[i + 1..])),
            _ => {}
        }
        i += 1;
    }
    (rest, None)
}

/// Splits `${var/pat/rep}` at the first unescaped `/` separating pattern and replacement.
pub fn split_subst_pat_rep(rest: &str) -> (&str, &str) {
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'/' {
            return (&rest[..i], &rest[i + 1..]);
        }
        i += 1;
    }
    (rest, "")
}

/// Parses parameter name, optional `[subscript]`, and remaining operator tail from `${body}`.
pub fn parse_param_head(body: &str) -> Result<(&str, Option<&str>, &str), String> {
    let bytes = body.as_bytes();
    if bytes.is_empty() {
        return Err("empty parameter name".to_owned());
    }
    if matches!(bytes[0], b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!') {
        return Ok((&body[..1], None, &body[1..]));
    }
    if bytes[0].is_ascii_digit() {
        let mut i = 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        return Ok((&body[..i], None, &body[i..]));
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err(format!("bad substitution: ${{{body}}}"));
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let name = &body[..i];
    if bytes.get(i) == Some(&b'[') {
        let sub_start = i + 1;
        let mut depth = 1usize;
        i += 1;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'[' {
                depth += 1;
            } else if bytes[i] == b']' {
                depth -= 1;
            }
            i += 1;
        }
        if depth != 0 {
            return Err(format!("unclosed array subscript in ${{{body}}}"));
        }
        return Ok((name, Some(&body[sub_start..i - 1]), &body[i..]));
    }
    Ok((name, None, &body[i..]))
}

pub fn parse_default_op(op_rest: &str) -> Option<(bool, char, &str)> {
    let bytes = op_rest.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b':' && matches!(bytes[1], b'-' | b'=' | b'?' | b'+') {
        return Some((true, bytes[1] as char, &op_rest[2..]));
    }
    if !bytes.is_empty() && matches!(bytes[0], b'-' | b'=' | b'?' | b'+') {
        return Some((false, bytes[0] as char, &op_rest[1..]));
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn eval_default_op(
    name: &str,
    sub: Option<&str>,
    colon: bool,
    op: char,
    arg: &str,
    in_dq: bool,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<ParamResult, String> {
    let lookup = lookup_param(name, sub, state)?;
    let (is_set, is_nonempty, cur_val) = match &lookup {
        ParamLookup::Scalar(Some(v)) => (true, !v.is_empty(), Some(v.clone())),
        ParamLookup::Scalar(None) => (false, false, None),
        ParamLookup::Array { elems, .. } => {
            let non_empty = elems.iter().any(|e| !e.is_empty());
            (!elems.is_empty(), non_empty, None)
        }
    };
    let present = if colon { is_set && is_nonempty } else { is_set };

    match op {
        '-' => {
            if present {
                Ok(lookup_to_result(lookup))
            } else {
                Ok(ParamResult::Pieces(expand_param_word_pieces(
                    arg, in_dq, false, state, cb,
                )?))
            }
        }
        '+' => {
            if present {
                Ok(ParamResult::Pieces(expand_param_word_pieces(
                    arg, in_dq, false, state, cb,
                )?))
            } else {
                Ok(ParamResult::Pieces(Vec::new()))
            }
        }
        '=' => {
            if present {
                Ok(ParamResult::Scalar(cur_val.unwrap_or_default()))
            } else {
                let val =
                    pieces_to_string(&expand_param_word_pieces(arg, in_dq, false, state, cb)?);
                if let Some(s) = sub {
                    let idx = (!state.scopes.get(name).is_some_and(|e| e.is_assoc()))
                        .then(|| eval_arith(s, state))
                        .transpose()?;
                    state
                        .scopes
                        .set_array_elem(name, s, idx, val.clone(), false)?;
                } else {
                    state.set_var(name, val.clone())?;
                }
                Ok(ParamResult::Scalar(val))
            }
        }
        '?' => {
            if present {
                Ok(lookup_to_result(lookup))
            } else {
                let msg = if arg.is_empty() {
                    "parameter null or not set".to_owned()
                } else {
                    pieces_to_string(&expand_param_word_pieces(arg, in_dq, false, state, cb)?)
                };
                Err(format!("{name}: {msg}"))
            }
        }
        _ => unreachable!(),
    }
}

pub fn lookup_to_result(lookup: ParamLookup) -> ParamResult {
    match lookup {
        ParamLookup::Scalar(v) => ParamResult::Scalar(v.unwrap_or_default()),
        ParamLookup::Array {
            elems,
            join_with_ifs,
        } => ParamResult::Array {
            elems,
            join_with_ifs,
        },
    }
}
