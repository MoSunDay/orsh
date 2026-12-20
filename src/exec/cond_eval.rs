//! Evaluation of Bash `[[ ... ]]` conditional expressions (file/int/string/glob/regex + `BASH_REMATCH`).

use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::Path;

use crate::arith::eval_arith;
use crate::ast::CondExpr;
use crate::exec::{exec_expand_nosplit, exec_expand_pattern};
use crate::expand::glob::glob_match;
use crate::jobs::JobTable;
use crate::regex::regex_search;
use crate::state::ShellState;
use crate::sys::tty::is_tty;

/// Evaluates a `[[ ... ]]` conditional AST returning `Ok(true)` (exit 0) or `Ok(false)` (exit 1).
pub fn eval_cond_expr(
    expr: &CondExpr,
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> Result<bool, String> {
    match expr {
        CondExpr::Not(inner) => Ok(!eval_cond_expr(inner, state, jobs)?),
        CondExpr::And(l, r) => {
            if !eval_cond_expr(l, state, jobs)? {
                return Ok(false);
            }
            eval_cond_expr(r, state, jobs)
        }
        CondExpr::Or(l, r) => {
            if eval_cond_expr(l, state, jobs)? {
                return Ok(true);
            }
            eval_cond_expr(r, state, jobs)
        }
        CondExpr::Word(w) => {
            let v = expand_one(w, state, jobs)?;
            Ok(!v.is_empty())
        }
        CondExpr::Unary { op, arg } => {
            let val = expand_one(arg, state, jobs)?;
            eval_unary_test(op, &val, state)
        }
        CondExpr::Binary { left, op, right } => {
            let lhs = expand_one(left, state, jobs)?;
            match op.as_str() {
                "==" | "=" => {
                    let pat = expand_pat(right, state, jobs)?;
                    Ok(glob_match(
                        &pat,
                        &lhs,
                        state.options.nocasematch,
                        state.options.extglob,
                    ))
                }
                "!=" => {
                    let pat = expand_pat(right, state, jobs)?;
                    Ok(!glob_match(
                        &pat,
                        &lhs,
                        state.options.nocasematch,
                        state.options.extglob,
                    ))
                }
                "=~" => {
                    let pat = expand_regex_word(right, state, jobs)?;
                    match regex_search(&pat, &lhs, state.options.nocasematch)? {
                        Some(groups) => {
                            state.bash_rematch = groups;
                            Ok(true)
                        }
                        None => {
                            state.bash_rematch.clear();
                            Ok(false)
                        }
                    }
                }
                "<" => {
                    let rhs = expand_one(right, state, jobs)?;
                    Ok(lhs < rhs)
                }
                ">" => {
                    let rhs = expand_one(right, state, jobs)?;
                    Ok(lhs > rhs)
                }
                "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                    let rhs = expand_one(right, state, jobs)?;
                    let a = eval_arith(&lhs, state)?;
                    let b = eval_arith(&rhs, state)?;
                    Ok(match op.as_str() {
                        "-eq" => a == b,
                        "-ne" => a != b,
                        "-lt" => a < b,
                        "-le" => a <= b,
                        "-gt" => a > b,
                        "-ge" => a >= b,
                        _ => unreachable!(),
                    })
                }
                "-ef" | "-nt" | "-ot" => {
                    let rhs = expand_one(right, state, jobs)?;
                    Ok(eval_file_cmp(op, &lhs, &rhs))
                }
                _ => Err(format!("unknown conditional operator: {op}")),
            }
        }
    }
}

/// Evaluates POSIX/Bash unary test operator (shared by `[[ ... ]]` and `test`/`[`).
pub fn eval_unary_test(op: &str, val: &str, state: &ShellState) -> Result<bool, String> {
    let p = Path::new(val);
    let ok = match op {
        "-z" => val.is_empty(),
        "-n" => !val.is_empty(),
        "-e" | "-a" => p.exists(),
        "-f" => fs::metadata(p).is_ok_and(|m| m.is_file()),
        "-d" => fs::metadata(p).is_ok_and(|m| m.is_dir()),
        "-L" | "-h" => fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()),
        "-s" => fs::metadata(p).is_ok_and(|m| m.len() > 0),
        "-r" => access_check(val, libc::R_OK),
        "-w" => access_check(val, libc::W_OK),
        "-x" => access_check(val, libc::X_OK),
        "-b" => fs::metadata(p).is_ok_and(|m| m.file_type().is_block_device()),
        "-c" => fs::metadata(p).is_ok_and(|m| m.file_type().is_char_device()),
        "-p" => fs::metadata(p).is_ok_and(|m| m.file_type().is_fifo()),
        "-S" => fs::metadata(p).is_ok_and(|m| m.file_type().is_socket()),
        "-u" => fs::metadata(p).is_ok_and(|m| (m.permissions().mode() & 0o4000) != 0),
        "-g" => fs::metadata(p).is_ok_and(|m| (m.permissions().mode() & 0o2000) != 0),
        "-k" => fs::metadata(p).is_ok_and(|m| (m.permissions().mode() & 0o1000) != 0),
        "-O" => fs::metadata(p).is_ok_and(|m| m.uid() == crate::sys::proc::get_euid()),
        "-G" => fs::metadata(p).is_ok_and(|m| m.gid() == unsafe { libc::getegid() }),
        "-t" => val.trim().parse::<i32>().is_ok_and(is_tty),
        "-v" => check_var_is_set(val, state),
        "-R" => state
            .scopes
            .get_raw(val)
            .is_some_and(|e| e.attrs.is_nameref()),
        "-o" => state.options.get_named_option(val).unwrap_or(false),
        "-N" => fs::metadata(p).is_ok_and(|m| m.mtime() >= m.atime()),
        _ => return Err(format!("unknown unary test operator: {op}")),
    };
    Ok(ok)
}

fn check_var_is_set(spec: &str, state: &ShellState) -> bool {
    if let Some((base, rest)) = spec.split_once('[') {
        if let Some(sub) = rest.strip_suffix(']') {
            let Some(entry) = state.scopes.get(base) else {
                return matches!(
                    base,
                    "PIPESTATUS"
                        | "FUNCNAME"
                        | "DIRSTACK"
                        | "BASH_SOURCE"
                        | "BASH_LINENO"
                        | "BASH_REMATCH"
                );
            };
            if entry.is_assoc() {
                return entry.get_assoc(sub).is_some();
            }
            if sub == "@" || sub == "*" {
                return !entry.all_elements().is_empty();
            }
            let idx = sub
                .trim()
                .parse::<i64>()
                .ok()
                .or_else(|| state.get_int_fast(sub.trim()))
                .unwrap_or(0);
            return entry.get_indexed(idx).is_some();
        }
    }
    if state.scopes.get(spec).is_some_and(|e| e.is_set()) {
        return true;
    }
    matches!(
        spec,
        "RANDOM"
            | "SRANDOM"
            | "SECONDS"
            | "EPOCHSECONDS"
            | "EPOCHREALTIME"
            | "LINENO"
            | "BASHPID"
            | "BASH_SUBSHELL"
            | "PPID"
            | "UID"
            | "EUID"
            | "DIRSTACK"
    )
}

pub fn eval_file_cmp(op: &str, lhs: &str, rhs: &str) -> bool {
    let ml = fs::metadata(lhs).ok();
    let mr = fs::metadata(rhs).ok();
    match (op, ml, mr) {
        ("-ef", Some(a), Some(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        ("-nt", Some(a), Some(b)) => (a.mtime(), a.mtime_nsec()) > (b.mtime(), b.mtime_nsec()),
        ("-nt", Some(_), None) => true,
        ("-ot", Some(a), Some(b)) => (a.mtime(), a.mtime_nsec()) < (b.mtime(), b.mtime_nsec()),
        ("-ot", None, Some(_)) => true,
        _ => false,
    }
}

fn access_check(path: &str, mode: libc::c_int) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: `cpath` is a valid NUL-terminated string.
    unsafe { libc::access(cpath.as_ptr(), mode) == 0 }
}

fn expand_one(w: &str, state: &mut ShellState, _jobs: &mut JobTable) -> Result<String, String> {
    exec_expand_nosplit(w, state)
}

fn expand_pat(w: &str, state: &mut ShellState, _jobs: &mut JobTable) -> Result<String, String> {
    exec_expand_pattern(w, state)
}

/// Expands regex RHS in `[[ s =~ pat ]]`: quoted parts escape ERE metachars, unquoted parts stay regex.
fn expand_regex_word(
    w: &str,
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> Result<String, String> {
    // If the entire pattern is quoted, escape regex metacharacters (Bash 3.2+ rule).
    let fully_quoted = (w.starts_with('\'') && w.ends_with('\'') && w.len() >= 2)
        || (w.starts_with('"') && w.ends_with('"') && w.len() >= 2);
    let expanded = expand_one(w, state, jobs)?;
    if fully_quoted {
        let mut out = String::with_capacity(expanded.len());
        for c in expanded.chars() {
            if matches!(
                c,
                '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
            ) {
                out.push('\\');
            }
            out.push(c);
        }
        Ok(out)
    } else {
        Ok(expanded)
    }
}
