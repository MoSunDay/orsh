//! Register-file execution kernel and zero-alloc pattern stripping for compiled fast loops.

use crate::exec::fast_arith::{eval_node, ArithNode, IntSlotTable};
use crate::exec::fast_loop::{var_is_fast_safe, FastPat, FastStmt, StrSlotTable};
use crate::exec::ExecFlow;
use crate::state::ShellState;
use crate::sys::signal::peek_sigint;

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_compiled_loop(
    init: Option<&ArithNode>,
    cond: Option<&ArithNode>,
    step: Option<&ArithNode>,
    is_until: bool,
    stmts: &[FastStmt],
    int_slots: &IntSlotTable,
    str_slots: &StrSlotTable,
    state: &mut ShellState,
) -> Option<ExecFlow> {
    for name in &int_slots.names {
        if !var_is_fast_safe(name, state) || str_slots.names.contains(name) {
            return None;
        }
    }
    for name in &str_slots.names {
        if !var_is_fast_safe(name, state) {
            return None;
        }
    }

    let mut iregs: Vec<i64> = int_slots
        .names
        .iter()
        .map(|n| {
            state
                .get_int_fast(n)
                .or_else(|| state.get_var_str(n).and_then(|s| s.trim().parse().ok()))
                .unwrap_or(0)
        })
        .collect();
    let mut sregs: Vec<String> = str_slots
        .names
        .iter()
        .map(|n| state.get_var_str(n).unwrap_or_default())
        .collect();

    if let Some(init_n) = init {
        eval_node(init_n, &mut iregs)?;
    }

    let mut last_status = 0i32;
    let mut iter_count = 0u64;
    let mut tmp = String::new();

    loop {
        if (iter_count & 1023) == 0 && peek_sigint() {
            last_status = 130;
            break;
        }
        iter_count += 1;

        if let Some(c) = cond {
            let cv = eval_node(c, &mut iregs)?;
            let keep_going = if is_until { cv == 0 } else { cv != 0 };
            if !keep_going {
                break;
            }
        }

        for stmt in stmts {
            match stmt {
                FastStmt::Arith(node) => {
                    let v = eval_node(node, &mut iregs)?;
                    last_status = i32::from(v == 0);
                }
                FastStmt::AssignLit { dst, lit } => {
                    sregs[*dst].clear();
                    sregs[*dst].push_str(lit);
                    last_status = 0;
                }
                FastStmt::AssignCopy { dst, src } => {
                    if dst != src {
                        tmp.clear();
                        tmp.push_str(&sregs[*src]);
                        std::mem::swap(&mut sregs[*dst], &mut tmp);
                    }
                    last_status = 0;
                }
                FastStmt::AssignStrLen { dst_int, src_str } => {
                    iregs[*dst_int] = sregs[*src_str].chars().count() as i64;
                    last_status = 0;
                }
                FastStmt::AssignStripPrefix {
                    dst,
                    src,
                    pat,
                    longest,
                } => {
                    let res = apply_strip_prefix(&sregs[*src], pat, *longest);
                    tmp.clear();
                    tmp.push_str(res);
                    sregs[*dst].clear();
                    sregs[*dst].push_str(&tmp);
                    last_status = 0;
                }
                FastStmt::AssignStripSuffix {
                    dst,
                    src,
                    pat,
                    longest,
                } => {
                    let res = apply_strip_suffix(&sregs[*src], pat, *longest);
                    tmp.clear();
                    tmp.push_str(res);
                    sregs[*dst].clear();
                    sregs[*dst].push_str(&tmp);
                    last_status = 0;
                }
            }
        }

        if let Some(st) = step {
            eval_node(st, &mut iregs)?;
        }
    }

    for (i, name) in int_slots.names.iter().enumerate() {
        let _ = state.set_int_fast(name, iregs[i]);
    }
    for (i, name) in str_slots.names.iter().enumerate() {
        let _ = state.set_var(name, std::mem::take(&mut sregs[i]));
    }
    state.last_status = last_status;
    Some(ExecFlow::Normal(last_status))
}

#[inline]
fn apply_strip_prefix<'a>(s: &'a str, pat: &FastPat, longest: bool) -> &'a str {
    match pat {
        FastPat::Literal(lit) => s.strip_prefix(lit.as_str()).unwrap_or(s),
        FastPat::PrefixStar(suf) => {
            if suf.is_empty() {
                if longest {
                    ""
                } else {
                    s
                }
            } else if longest {
                s.rfind(suf.as_str())
                    .map(|i| &s[i + suf.len()..])
                    .unwrap_or(s)
            } else {
                s.find(suf.as_str())
                    .map(|i| &s[i + suf.len()..])
                    .unwrap_or(s)
            }
        }
        FastPat::SuffixStar(pre) => {
            if s.starts_with(pre.as_str()) {
                if longest {
                    ""
                } else {
                    &s[pre.len()..]
                }
            } else {
                s
            }
        }
    }
}

#[inline]
fn apply_strip_suffix<'a>(s: &'a str, pat: &FastPat, longest: bool) -> &'a str {
    match pat {
        FastPat::Literal(lit) => s.strip_suffix(lit.as_str()).unwrap_or(s),
        FastPat::SuffixStar(pre) => {
            if pre.is_empty() {
                if longest {
                    ""
                } else {
                    s
                }
            } else if longest {
                s.find(pre.as_str()).map(|i| &s[..i]).unwrap_or(s)
            } else {
                s.rfind(pre.as_str()).map(|i| &s[..i]).unwrap_or(s)
            }
        }
        FastPat::PrefixStar(suf) => {
            if s.ends_with(suf.as_str()) {
                if longest {
                    ""
                } else {
                    &s[..s.len() - suf.len()]
                }
            } else {
                s
            }
        }
    }
}
