//! Zero-allocation arithmetic lvalue resolution, compound operators, and overflow-safe integer ops.

use crate::arith::eval::eval_tokens;
use crate::arith::{lex_arith, ArithTok};
use crate::state::ShellState;

const MAX_VAR_RECURSION: usize = 32;

#[derive(Debug, Clone)]
pub(crate) enum LValue<'a> {
    Var(&'a str),
    Elem {
        name: &'a str,
        key: String,
        idx: Option<i64>,
    },
}

pub(crate) fn read_lvalue(
    state: &mut ShellState,
    lv: &LValue<'_>,
    depth: usize,
) -> Result<i64, String> {
    match lv {
        LValue::Var(name) => {
            if let Some(n) = state.get_int_fast(name) {
                return Ok(n);
            }
            let Some(raw) = state.get_var_str_mut(name) else {
                if state.options.nounset {
                    return Err(format!("{name}: unbound variable"));
                }
                return Ok(0);
            };
            eval_nested_str(state, &raw, depth)
        }
        LValue::Elem { name, key, idx } => {
            let raw = state.scopes.get(name).and_then(|e| match idx {
                Some(i) => e.get_indexed(*i).map(|c| c.into_owned()),
                None => e.get_assoc(key).map(str::to_owned),
            });
            match raw {
                Some(s) => eval_nested_str(state, &s, depth),
                None => Ok(0),
            }
        }
    }
}

pub(crate) fn eval_nested_str(
    state: &mut ShellState,
    raw: &str,
    depth: usize,
) -> Result<i64, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(0);
    }
    if let Ok(n) = t.parse::<i64>() {
        return Ok(n);
    }
    if depth >= MAX_VAR_RECURSION {
        return Err("arithmetic recursion limit exceeded".to_owned());
    }
    let toks = lex_arith(t)?;
    eval_tokens(&toks, state, depth + 1)
}

pub(crate) fn write_lvalue(
    state: &mut ShellState,
    lv: &LValue<'_>,
    val: i64,
) -> Result<(), String> {
    match lv {
        LValue::Var(name) => state.set_int_fast(name, val),
        LValue::Elem { name, key, idx } => {
            state
                .scopes
                .set_array_elem(name, key, *idx, val.to_string(), false)
        }
    }
}

pub(crate) fn apply_compound_op(cur: i64, op: &ArithTok, rhs: i64) -> Result<i64, String> {
    Ok(match op {
        ArithTok::PlusEq => cur.wrapping_add(rhs),
        ArithTok::MinusEq => cur.wrapping_sub(rhs),
        ArithTok::StarEq => cur.wrapping_mul(rhs),
        ArithTok::SlashEq => safe_div(cur, rhs)?,
        ArithTok::PercentEq => safe_rem(cur, rhs)?,
        ArithTok::ShlEq => cur.wrapping_shl(rhs as u32),
        ArithTok::ShrEq => cur.wrapping_shr(rhs as u32),
        ArithTok::AmpEq => cur & rhs,
        ArithTok::CaretEq => cur ^ rhs,
        ArithTok::PipeEq => cur | rhs,
        _ => rhs,
    })
}

pub(crate) fn safe_div(a: i64, b: i64) -> Result<i64, String> {
    if b == 0 {
        return Err("division by 0".to_owned());
    }
    Ok(a.wrapping_div(b))
}

pub(crate) fn safe_rem(a: i64, b: i64) -> Result<i64, String> {
    if b == 0 {
        return Err("division by 0".to_owned());
    }
    Ok(a.wrapping_rem(b))
}

pub(crate) fn pow_i64(mut base: i64, mut exp: u64) -> i64 {
    let mut acc: i64 = 1;
    while exp > 0 {
        if (exp & 1) == 1 {
            acc = acc.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exp >>= 1;
    }
    acc
}
