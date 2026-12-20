//! Compiled zero-allocation fast loop frontend for pure arithmetic & parameter-expansion loops
//! (`while (( ... ))`, `until (( ... ))`, `for (( init; cond; step ))`).
//!
//! Strictly preserves 100% Bash 5.2 semantics by gating on absence of traps, `set -e`/`-x`/`-u`,
//! and `readonly`/nameref/case-transform/array variables.

use crate::ast::{AssignValue, Command, CompoundCommand, Program};
use crate::exec::fast_arith::{compile_arith, ArithNode, IntSlotTable};
use crate::exec::fast_loop_exec::execute_compiled_loop;
use crate::exec::ExecFlow;
use crate::state::var::{VarAttrs, VarValue};
use crate::state::ShellState;

/// Pre-compiled zero-allocation string pattern for `${v#pat}` / `${v%pat}`.
#[derive(Debug, Clone)]
pub(crate) enum FastPat {
    Literal(String),
    PrefixStar(String),
    SuffixStar(String),
}

#[derive(Debug, Clone)]
pub(crate) enum FastStmt {
    Arith(ArithNode),
    AssignLit {
        dst: usize,
        lit: String,
    },
    AssignCopy {
        dst: usize,
        src: usize,
    },
    AssignStripPrefix {
        dst: usize,
        src: usize,
        pat: FastPat,
        longest: bool,
    },
    AssignStripSuffix {
        dst: usize,
        src: usize,
        pat: FastPat,
        longest: bool,
    },
    AssignStrLen {
        dst_int: usize,
        src_str: usize,
    },
}

#[derive(Default)]
pub(crate) struct StrSlotTable {
    pub(crate) names: Vec<String>,
}

impl StrSlotTable {
    fn intern(&mut self, name: &str) -> usize {
        if let Some(pos) = self.names.iter().position(|n| n == name) {
            return pos;
        }
        let id = self.names.len();
        self.names.push(name.to_owned());
        id
    }
}

fn can_use_fast_loop(state: &ShellState) -> bool {
    !state.options.xtrace
        && !state.options.errexit
        && !state.options.nounset
        && state.traps.is_empty()
}

pub(crate) fn var_is_fast_safe(name: &str, state: &ShellState) -> bool {
    if matches!(
        name,
        "RANDOM" | "SECONDS" | "LINENO" | "OPTIND" | "ZSH_THEME" | "PATH" | "IFS" | "PWD" | "path"
    ) {
        return false;
    }
    let Some(entry) = state.scopes.get_raw(name) else {
        return true;
    };
    if entry.attrs.is_readonly()
        || entry.attrs.is_nameref()
        || entry.attrs.has(VarAttrs::LOWERCASE)
        || entry.attrs.has(VarAttrs::UPPERCASE)
        || entry.attrs.is_exported()
    {
        return false;
    }
    !matches!(entry.value, VarValue::Indexed(_) | VarValue::Assoc(_))
}

fn extract_single_arith_cond(prog: &Program) -> Option<&str> {
    if prog.items.len() != 1 || prog.items[0].background {
        return None;
    }
    let list = &prog.items[0].list;
    if !list.rest.is_empty()
        || list.first.negated
        || list.first.timed
        || list.first.segments.len() != 1
    {
        return None;
    }
    match &list.first.segments[0].command {
        Command::Compound {
            body: CompoundCommand::ArithCmd(expr),
            redirs,
            ..
        } if redirs.is_empty() => Some(expr.as_str()),
        _ => None,
    }
}

fn compile_body(
    body: &Program,
    int_slots: &mut IntSlotTable,
    str_slots: &mut StrSlotTable,
) -> Option<Vec<FastStmt>> {
    let mut stmts = Vec::with_capacity(body.items.len());
    for item in &body.items {
        if item.background {
            return None;
        }
        let list = &item.list;
        if !list.rest.is_empty()
            || list.first.negated
            || list.first.timed
            || list.first.segments.len() != 1
        {
            return None;
        }
        match &list.first.segments[0].command {
            Command::Compound {
                body: CompoundCommand::ArithCmd(expr),
                redirs,
                ..
            } if redirs.is_empty() => {
                stmts.push(FastStmt::Arith(compile_arith(expr, int_slots)?));
            }
            Command::Simple(sc)
                if sc.words.is_empty() && sc.redirs.is_empty() && !sc.assigns.is_empty() =>
            {
                for a in &sc.assigns {
                    if a.index.is_some() || a.append {
                        return None;
                    }
                    let AssignValue::Scalar(ref rhs) = a.value else {
                        return None;
                    };
                    stmts.push(compile_scalar_assign(&a.name, rhs, int_slots, str_slots)?);
                }
            }
            _ => return None,
        }
    }
    Some(stmts)
}

fn compile_scalar_assign(
    name: &str,
    rhs: &str,
    int_slots: &mut IntSlotTable,
    str_slots: &mut StrSlotTable,
) -> Option<FastStmt> {
    let inner = if rhs.len() >= 2 && rhs.starts_with('"') && rhs.ends_with('"') {
        let s = &rhs[1..rhs.len() - 1];
        if s.contains('"') || s.contains('\\') || s.contains('`') {
            return None;
        }
        s
    } else if rhs
        .bytes()
        .any(|b| matches!(b, b'"' | b'\'' | b'\\' | b'`'))
    {
        return None;
    } else {
        rhs
    };

    if !inner.contains('$') {
        return Some(FastStmt::AssignLit {
            dst: str_slots.intern(name),
            lit: inner.to_owned(),
        });
    }

    if let Some(expr) = inner.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        if expr.contains('$') || expr.contains('}') {
            return None;
        }
        if let Some(var) = expr.strip_prefix('#') {
            if is_ident(var) {
                return Some(FastStmt::AssignStrLen {
                    dst_int: int_slots.intern(name),
                    src_str: str_slots.intern(var),
                });
            }
            return None;
        }
        if is_ident(expr) {
            return Some(FastStmt::AssignCopy {
                dst: str_slots.intern(name),
                src: str_slots.intern(expr),
            });
        }
        let op_pos = expr.find(['#', '%'])?;
        let var = &expr[..op_pos];
        if !is_ident(var) {
            return None;
        }
        let rest = &expr[op_pos..];
        let (is_prefix, longest, pat_raw) = if let Some(p) = rest.strip_prefix("##") {
            (true, true, p)
        } else if let Some(p) = rest.strip_prefix('#') {
            (true, false, p)
        } else if let Some(p) = rest.strip_prefix("%%") {
            (false, true, p)
        } else {
            (false, false, rest.strip_prefix('%')?)
        };
        let pat = compile_fast_pat(pat_raw)?;
        let dst = str_slots.intern(name);
        let src = str_slots.intern(var);
        return Some(if is_prefix {
            FastStmt::AssignStripPrefix {
                dst,
                src,
                pat,
                longest,
            }
        } else {
            FastStmt::AssignStripSuffix {
                dst,
                src,
                pat,
                longest,
            }
        });
    }

    if let Some(var) = inner.strip_prefix('$') {
        if is_ident(var) {
            return Some(FastStmt::AssignCopy {
                dst: str_slots.intern(name),
                src: str_slots.intern(var),
            });
        }
    }
    None
}

fn compile_fast_pat(pat: &str) -> Option<FastPat> {
    if pat.bytes().any(|b| matches!(b, b'?' | b'[' | b'\\' | b'$')) {
        return None;
    }
    let stars = pat.bytes().filter(|&b| b == b'*').count();
    if stars == 0 {
        return Some(FastPat::Literal(pat.to_owned()));
    }
    if stars == 1 {
        if let Some(suf) = pat.strip_prefix('*') {
            return Some(FastPat::PrefixStar(suf.to_owned()));
        }
        if let Some(pre) = pat.strip_suffix('*') {
            return Some(FastPat::SuffixStar(pre.to_owned()));
        }
    }
    None
}

fn is_ident(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Fast path for `while (( cond )); do body; done` and `until (( cond )); do body; done`.
pub fn try_fast_while_until(
    cond: &Program,
    body: &Program,
    is_until: bool,
    state: &mut ShellState,
) -> Option<ExecFlow> {
    if !can_use_fast_loop(state) {
        return None;
    }
    let cond_expr = extract_single_arith_cond(cond)?;
    let mut int_slots = IntSlotTable::default();
    let mut str_slots = StrSlotTable::default();
    let cond_node = compile_arith(cond_expr, &mut int_slots)?;
    let stmts = compile_body(body, &mut int_slots, &mut str_slots)?;
    execute_compiled_loop(
        None,
        Some(&cond_node),
        None,
        is_until,
        &stmts,
        &int_slots,
        &str_slots,
        state,
    )
}

/// Fast path for `for (( init; cond; step )); do body; done`.
pub fn try_fast_cfor(
    init: &str,
    cond: &str,
    step: &str,
    body: &Program,
    state: &mut ShellState,
) -> Option<ExecFlow> {
    if !can_use_fast_loop(state) {
        return None;
    }
    let mut int_slots = IntSlotTable::default();
    let mut str_slots = StrSlotTable::default();
    let init_node = if init.trim().is_empty() {
        None
    } else {
        Some(compile_arith(init, &mut int_slots)?)
    };
    let cond_node = if cond.trim().is_empty() {
        None
    } else {
        Some(compile_arith(cond, &mut int_slots)?)
    };
    let step_node = if step.trim().is_empty() {
        None
    } else {
        Some(compile_arith(step, &mut int_slots)?)
    };
    let stmts = compile_body(body, &mut int_slots, &mut str_slots)?;
    execute_compiled_loop(
        init_node.as_ref(),
        cond_node.as_ref(),
        step_node.as_ref(),
        false,
        &stmts,
        &int_slots,
        &str_slots,
        state,
    )
}
