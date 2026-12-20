//! Full Bash `${...}` parameter expansion parser & evaluator.

use crate::arith::eval_arith;
use crate::expand::glob::{replace_glob, strip_prefix_glob, strip_suffix_glob, SubstMode};
use crate::expand::param_ops::{
    eval_default_op, lookup_param, modify_case, parse_default_op, parse_param_head, slice_elements,
    slice_string, split_slice_args, split_subst_pat_rep, transform_op, ParamLookup,
};
use crate::expand::{expand_pattern_word, expand_word_nosplit, ExpandCallbacks};
use crate::state::ShellState;

/// Outcome of expanding a `${...}` expression: either a scalar string or an array expansion.
#[derive(Debug, Clone)]
pub enum ParamResult {
    Scalar(String),
    Array {
        elems: Vec<String>,
        join_with_ifs: bool,
    },
}

/// Evaluates the body inside `${ body }`.
pub fn expand_braced_param(
    body: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<ParamResult, String> {
    if body.is_empty() {
        return Err("bad substitution: ${}".to_owned());
    }

    // 1. Length operator `${#...}` (distinguished from `${#}` which is positional count!)
    if let Some(rest) = body.strip_prefix('#') {
        if !rest.is_empty()
            && !matches!(
                rest.as_bytes()[0],
                b':' | b'-' | b'=' | b'?' | b'+' | b'#' | b'%' | b'/'
            )
        {
            return eval_length(rest, state, cb);
        }
    }

    // 2. Indirect / prefix / keys `${!...}` (distinguished from `${!}` = last bg pid!)
    if let Some(rest) = body.strip_prefix('!') {
        if !rest.is_empty()
            && !matches!(
                rest.as_bytes()[0],
                b':' | b'-' | b'=' | b'?' | b'+' | b'#' | b'%' | b'/'
            )
        {
            return eval_indirect(rest, state, cb);
        }
    }

    let (name, sub_raw, op_rest) = parse_param_head(body)?;
    let sub_expanded = match sub_raw {
        Some("@") => Some("@".to_owned()),
        Some("*") => Some("*".to_owned()),
        Some(s) => Some(expand_word_nosplit(s, state, cb)?),
        None => None,
    };

    // Fast path: plain `${var}` or `${arr[i]}` with no modifier.
    if op_rest.is_empty() {
        return match lookup_param(name, sub_expanded.as_deref(), state)? {
            ParamLookup::Scalar(Some(v)) => Ok(ParamResult::Scalar(v)),
            ParamLookup::Scalar(None) => {
                if state.options.nounset {
                    return Err(format!("{name}: unbound variable"));
                }
                Ok(ParamResult::Scalar(String::new()))
            }
            ParamLookup::Array {
                elems,
                join_with_ifs,
            } => Ok(ParamResult::Array {
                elems,
                join_with_ifs,
            }),
        };
    }

    // 3. Default / Assign / Error / Alternate: `:-`, `-`, `:=`, `=`, `:?`, `?`, `:+`, `+`
    if let Some((colon, op, arg)) = parse_default_op(op_rest) {
        return eval_default_op(name, sub_expanded.as_deref(), colon, op, arg, state, cb);
    }

    // 4. Substring slicing `${var:offset[:len]}` (note: `:-` etc. already handled above!)
    if let Some(slice_rest) = op_rest.strip_prefix(':') {
        let (off_s, len_s) = split_slice_args(slice_rest);
        let off_exp = expand_word_nosplit(off_s, state, cb)?;
        let offset = eval_arith(&off_exp, state)?;
        let length = match len_s {
            Some(ls) => {
                let le = expand_word_nosplit(ls, state, cb)?;
                Some(eval_arith(&le, state)?)
            }
            None => None,
        };
        return match lookup_param(name, sub_expanded.as_deref(), state)? {
            ParamLookup::Scalar(v) => Ok(ParamResult::Scalar(slice_string(
                &v.unwrap_or_default(),
                offset,
                length,
            )?)),
            ParamLookup::Array {
                elems,
                join_with_ifs,
            } => Ok(ParamResult::Array {
                elems: slice_elements(&elems, offset, length)?,
                join_with_ifs,
            }),
        };
    }

    // Remaining modifiers read current value (respecting `nounset`).
    let lookup = lookup_param(name, sub_expanded.as_deref(), state)?;
    if matches!(&lookup, ParamLookup::Scalar(None)) && state.options.nounset {
        return Err(format!("{name}: unbound variable"));
    }

    // 5. Prefix / Suffix strip: `##`, `#`, `%%`, `%`
    if let Some(pat_raw) = op_rest.strip_prefix("##") {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            strip_prefix_glob(
                s,
                &pat,
                true,
                state.options.nocasematch,
                state.options.extglob,
            )
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix('#') {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            strip_prefix_glob(
                s,
                &pat,
                false,
                state.options.nocasematch,
                state.options.extglob,
            )
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix("%%") {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            strip_suffix_glob(
                s,
                &pat,
                true,
                state.options.nocasematch,
                state.options.extglob,
            )
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix('%') {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            strip_suffix_glob(
                s,
                &pat,
                false,
                state.options.nocasematch,
                state.options.extglob,
            )
        }));
    }

    // 6. Pattern substitution: `//`, `/#`, `/%`, `/`
    if let Some(sub_body) = op_rest.strip_prefix('/') {
        let (mode, rest) = if let Some(r) = sub_body.strip_prefix('/') {
            (SubstMode::All, r)
        } else if let Some(r) = sub_body.strip_prefix('#') {
            (SubstMode::Prefix, r)
        } else if let Some(r) = sub_body.strip_prefix('%') {
            (SubstMode::Suffix, r)
        } else {
            (SubstMode::First, sub_body)
        };
        let (pat_raw, rep_raw) = split_subst_pat_rep(rest);
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        let rep = expand_word_nosplit(rep_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            replace_glob(
                s,
                &pat,
                &rep,
                mode,
                state.options.nocasematch,
                state.options.extglob,
            )
        }));
    }

    // 7. Case modification: `^^`, `^`, `,,`, `,`
    if let Some(pat_raw) = op_rest.strip_prefix("^^") {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            modify_case(s, &pat, true, true)
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix('^') {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            modify_case(s, &pat, true, false)
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix(",,") {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            modify_case(s, &pat, false, true)
        }));
    }
    if let Some(pat_raw) = op_rest.strip_prefix(',') {
        let pat = expand_pattern_word(pat_raw, state, cb)?;
        return Ok(apply_to_lookup(lookup, |s| {
            modify_case(s, &pat, false, false)
        }));
    }

    // 8. Transformation operator: `@Q`, `@U`, `@u`, `@L`, `@A`, `@a`
    if let Some(tr) = op_rest.strip_prefix('@') {
        if let Some(op_ch) = tr.chars().next() {
            return match lookup {
                ParamLookup::Scalar(v) => Ok(ParamResult::Scalar(transform_op(
                    name,
                    &v.unwrap_or_default(),
                    op_ch,
                    state,
                )?)),
                ParamLookup::Array {
                    elems,
                    join_with_ifs,
                } => {
                    let mut out = Vec::with_capacity(elems.len());
                    for e in elems {
                        out.push(transform_op(name, &e, op_ch, state)?);
                    }
                    Ok(ParamResult::Array {
                        elems: out,
                        join_with_ifs,
                    })
                }
            };
        }
    }

    Err(format!("bad substitution: ${{{body}}}"))
}

fn eval_length(
    rest: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<ParamResult, String> {
    if rest == "@" || rest == "*" {
        return Ok(ParamResult::Scalar(state.positional().len().to_string()));
    }
    let (name, sub_raw, tail) = parse_param_head(rest)?;
    if !tail.is_empty() {
        return Err(format!("bad substitution: ${{#{rest}}}"));
    }
    let sub = match sub_raw {
        Some("@") => Some("@".to_owned()),
        Some("*") => Some("*".to_owned()),
        Some(s) => Some(expand_word_nosplit(s, state, cb)?),
        None => None,
    };
    let len = match lookup_param(name, sub.as_deref(), state)? {
        ParamLookup::Array { elems, .. } => elems.len(),
        ParamLookup::Scalar(Some(v)) => v.chars().count(),
        ParamLookup::Scalar(None) => {
            if state.options.nounset {
                return Err(format!("{name}: unbound variable"));
            }
            0
        }
    };
    Ok(ParamResult::Scalar(len.to_string()))
}

fn eval_indirect(
    rest: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<ParamResult, String> {
    // `${!prefix*}` / `${!prefix@}`
    if let Some(prefix) = rest.strip_suffix('@').or_else(|| rest.strip_suffix('*')) {
        if !prefix.contains('[') {
            let join_with_ifs = rest.ends_with('*');
            let keys: Vec<String> = state
                .scopes
                .merged_entries()
                .iter()
                .filter(|(k, e)| e.is_set() && k.starts_with(prefix))
                .map(|(k, _)| (*k).to_owned())
                .collect();
            return Ok(ParamResult::Array {
                elems: keys,
                join_with_ifs,
            });
        }
    }

    // `${!arr[@]}` / `${!arr[*]}` -> keys of array
    let (name, sub_raw, tail) = parse_param_head(rest)?;
    if matches!(sub_raw, Some("@") | Some("*")) && tail.is_empty() {
        let join_with_ifs = sub_raw == Some("*");
        let keys = match name {
            "PIPESTATUS" => (0..state.pipestatus.len()).map(|i| i.to_string()).collect(),
            "FUNCNAME" => (0..state.func_names.len()).map(|i| i.to_string()).collect(),
            "BASH_REMATCH" => (0..state.bash_rematch.len())
                .map(|i| i.to_string())
                .collect(),
            _ => state
                .scopes
                .get(name)
                .map(|e| e.all_keys())
                .unwrap_or_default(),
        };
        return Ok(ParamResult::Array {
            elems: keys,
            join_with_ifs,
        });
    }

    // True indirect expansion `${!ref_var}`
    let target_name = state.get_var_str(name).unwrap_or_default();
    if target_name.is_empty() {
        return Ok(ParamResult::Scalar(String::new()));
    }
    let next_body = format!("{target_name}{tail}");
    expand_braced_param(&next_body, state, cb)
}

fn apply_to_lookup(lookup: ParamLookup, f: impl Fn(&str) -> String) -> ParamResult {
    match lookup {
        ParamLookup::Scalar(v) => ParamResult::Scalar(f(&v.unwrap_or_default())),
        ParamLookup::Array {
            elems,
            join_with_ifs,
        } => ParamResult::Array {
            elems: elems.iter().map(|s| f(s)).collect(),
            join_with_ifs,
        },
    }
}
