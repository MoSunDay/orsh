//! Zero-allocation precedence-climbing 64-bit Bash arithmetic evaluator.

use crate::arith::ops::{
    apply_compound_op, pow_i64, read_lvalue, safe_div, safe_rem, write_lvalue, LValue,
};
use crate::arith::ArithTok;
use crate::state::ShellState;

struct ArithEval<'a, 's> {
    tokens: &'a [ArithTok],
    assoc_keys: &'a [String],
    pos: usize,
    state: &'s mut ShellState,
    depth: usize,
}

pub(crate) fn eval_tokens(
    tokens: &[ArithTok],
    state: &mut ShellState,
    depth: usize,
) -> Result<i64, String> {
    eval_tokens_with_keys(tokens, &[], state, depth)
}

pub(crate) fn eval_tokens_with_keys(
    tokens: &[ArithTok],
    assoc_keys: &[String],
    state: &mut ShellState,
    depth: usize,
) -> Result<i64, String> {
    let mut ev = ArithEval {
        tokens,
        assoc_keys,
        pos: 0,
        state,
        depth,
    };
    let val = ev.parse_comma(true)?;
    if !matches!(ev.peek(), ArithTok::Eof) {
        return Err(format!("arithmetic syntax error near {:?}", ev.peek()));
    }
    Ok(val)
}

impl<'a, 's> ArithEval<'a, 's> {
    #[inline(always)]
    fn peek(&self) -> &'a ArithTok {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    #[inline(always)]
    fn peek_at(&self, off: usize) -> &'a ArithTok {
        &self.tokens[(self.pos + off).min(self.tokens.len() - 1)]
    }

    #[inline(always)]
    fn advance(&mut self) -> &'a ArithTok {
        let t = &self.tokens[self.pos.min(self.tokens.len() - 1)];
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn parse_comma(&mut self, eval: bool) -> Result<i64, String> {
        let mut v = self.parse_assign(eval)?;
        while matches!(self.peek(), ArithTok::Comma) {
            self.advance();
            v = self.parse_assign(eval)?;
        }
        Ok(v)
    }

    fn parse_assign(&mut self, eval: bool) -> Result<i64, String> {
        // Fast 1-token lookahead: skip backtracking unless `Ident <assign-op>` or `Ident[...]`
        if let ArithTok::Ident(name) = self.peek() {
            let next = self.peek_at(1);
            if is_assign_op(next) {
                let name_ref: &'a str = name.as_str();
                self.pos += 1;
                let op = self.advance();
                let rhs = self.parse_assign(eval)?;
                if !eval {
                    return Ok(0);
                }
                let lv = LValue::Var(name_ref);
                let new_val = if matches!(op, ArithTok::Eq) {
                    rhs
                } else {
                    let cur = read_lvalue(self.state, &lv, self.depth)?;
                    apply_compound_op(cur, op, rhs)?
                };
                write_lvalue(self.state, &lv, new_val)?;
                return Ok(new_val);
            }
            if matches!(next, ArithTok::LBracket) {
                let saved = self.pos;
                if let Some(lv) = self.try_parse_lvalue(eval)? {
                    if is_assign_op(self.peek()) {
                        let op = self.advance();
                        let rhs = self.parse_assign(eval)?;
                        if !eval {
                            return Ok(0);
                        }
                        let new_val = if matches!(op, ArithTok::Eq) {
                            rhs
                        } else {
                            let cur = read_lvalue(self.state, &lv, self.depth)?;
                            apply_compound_op(cur, op, rhs)?
                        };
                        write_lvalue(self.state, &lv, new_val)?;
                        return Ok(new_val);
                    }
                }
                self.pos = saved;
            }
        }
        self.parse_ternary(eval)
    }

    fn try_parse_lvalue(&mut self, eval: bool) -> Result<Option<LValue<'a>>, String> {
        let ArithTok::Ident(name) = self.peek() else {
            return Ok(None);
        };
        let name_ref: &'a str = name.as_str();
        self.advance();
        if matches!(self.peek(), ArithTok::LBracket) {
            self.advance();
            let is_assoc = self
                .state
                .scopes
                .get(name_ref)
                .is_some_and(|e| e.is_assoc());
            if is_assoc {
                if !self.assoc_keys.is_empty() {
                    if let ArithTok::Num(slot) = self.peek() {
                        if let Some(resolved) = self.assoc_keys.get(*slot as usize) {
                            let key = resolved.clone();
                            self.advance();
                            if !matches!(self.peek(), ArithTok::RBracket) {
                                return Err("expected `]` in array subscript".to_owned());
                            }
                            self.advance();
                            return Ok(Some(LValue::Elem {
                                name: name_ref,
                                key,
                                idx: None,
                            }));
                        }
                    }
                }
                let mut key = String::new();
                while !matches!(self.peek(), ArithTok::RBracket | ArithTok::Eof) {
                    match self.advance() {
                        ArithTok::Ident(s) => key.push_str(s),
                        ArithTok::Num(n) => key.push_str(&n.to_string()),
                        _ => {}
                    }
                }
                if !matches!(self.peek(), ArithTok::RBracket) {
                    return Err("expected `]` in array subscript".to_owned());
                }
                self.advance();
                return Ok(Some(LValue::Elem {
                    name: name_ref,
                    key,
                    idx: None,
                }));
            }
            let idx = self.parse_comma(eval)?;
            if !matches!(self.peek(), ArithTok::RBracket) {
                return Err("expected `]` in array subscript".to_owned());
            }
            self.advance();
            return Ok(Some(LValue::Elem {
                name: name_ref,
                key: idx.to_string(),
                idx: Some(idx),
            }));
        }
        Ok(Some(LValue::Var(name_ref)))
    }

    fn parse_ternary(&mut self, eval: bool) -> Result<i64, String> {
        let cond = self.parse_lor(eval)?;
        if matches!(self.peek(), ArithTok::Question) {
            self.advance();
            let then_v = self.parse_comma(eval && cond != 0)?;
            if !matches!(self.peek(), ArithTok::Colon) {
                return Err("expected `:` in ternary expression".to_owned());
            }
            self.advance();
            let else_v = self.parse_ternary(eval && cond == 0)?;
            return Ok(if cond != 0 { then_v } else { else_v });
        }
        Ok(cond)
    }

    fn parse_lor(&mut self, eval: bool) -> Result<i64, String> {
        let mut v = self.parse_land(eval)?;
        while matches!(self.peek(), ArithTok::PipePipe) {
            self.advance();
            let r = self.parse_land(eval && v == 0)?;
            if eval {
                v = i64::from(v != 0 || r != 0);
            }
        }
        Ok(v)
    }

    fn parse_land(&mut self, eval: bool) -> Result<i64, String> {
        let mut v = self.parse_bin(eval, 0)?;
        while matches!(self.peek(), ArithTok::AmpAmp) {
            self.advance();
            let r = self.parse_bin(eval && v != 0, 0)?;
            if eval {
                v = i64::from(v != 0 && r != 0);
            }
        }
        Ok(v)
    }

    fn parse_bin(&mut self, eval: bool, min_prec: u8) -> Result<i64, String> {
        let mut lhs = self.parse_pow(eval)?;
        while let Some(prec) = bin_prec(self.peek()) {
            if prec < min_prec {
                break;
            }
            let op = self.advance();
            let rhs = self.parse_bin(eval, prec + 1)?;
            if eval {
                lhs = apply_bin_op(lhs, op, rhs)?;
            }
        }
        Ok(lhs)
    }

    fn parse_pow(&mut self, eval: bool) -> Result<i64, String> {
        let base = self.parse_unary(eval)?;
        if matches!(self.peek(), ArithTok::StarStar) {
            self.advance();
            let exp = self.parse_pow(eval)?;
            if !eval {
                return Ok(0);
            }
            if exp < 0 {
                return Err("exponent less than 0".to_owned());
            }
            return Ok(pow_i64(base, exp as u64));
        }
        Ok(base)
    }

    fn parse_unary(&mut self, eval: bool) -> Result<i64, String> {
        match self.peek() {
            ArithTok::Plus => {
                self.advance();
                self.parse_unary(eval)
            }
            ArithTok::Minus => {
                self.advance();
                let v = self.parse_unary(eval)?;
                Ok(if eval { v.wrapping_neg() } else { 0 })
            }
            ArithTok::Bang => {
                self.advance();
                let v = self.parse_unary(eval)?;
                Ok(if eval { i64::from(v == 0) } else { 0 })
            }
            ArithTok::Tilde => {
                self.advance();
                let v = self.parse_unary(eval)?;
                Ok(if eval { !v } else { 0 })
            }
            ArithTok::PlusPlus | ArithTok::MinusMinus => {
                let delta = if matches!(self.advance(), ArithTok::PlusPlus) {
                    1
                } else {
                    -1
                };
                let Some(lv) = self.try_parse_lvalue(eval)? else {
                    return Err("expected variable after `++`/`--`".to_owned());
                };
                if !eval {
                    return Ok(0);
                }
                let nv = read_lvalue(self.state, &lv, self.depth)?.wrapping_add(delta);
                write_lvalue(self.state, &lv, nv)?;
                Ok(nv)
            }
            _ => self.parse_primary(eval),
        }
    }

    fn parse_primary(&mut self, eval: bool) -> Result<i64, String> {
        match self.peek() {
            ArithTok::Num(n) => {
                let n = *n;
                self.advance();
                Ok(n)
            }
            ArithTok::LParen => {
                self.advance();
                let v = self.parse_comma(eval)?;
                if !matches!(self.peek(), ArithTok::RParen) {
                    return Err("expected `)` in arithmetic expression".to_owned());
                }
                self.advance();
                Ok(v)
            }
            ArithTok::Ident(_) => {
                let lv = self
                    .try_parse_lvalue(eval)?
                    .ok_or_else(|| "expected identifier".to_owned())?;
                if matches!(self.peek(), ArithTok::PlusPlus | ArithTok::MinusMinus) {
                    let delta = if matches!(self.advance(), ArithTok::PlusPlus) {
                        1
                    } else {
                        -1
                    };
                    if !eval {
                        return Ok(0);
                    }
                    let old = read_lvalue(self.state, &lv, self.depth)?;
                    write_lvalue(self.state, &lv, old.wrapping_add(delta))?;
                    return Ok(old);
                }
                if eval {
                    read_lvalue(self.state, &lv, self.depth)
                } else {
                    Ok(0)
                }
            }
            other => Err(format!(
                "unexpected token in arithmetic expression: {other:?}"
            )),
        }
    }
}

fn is_assign_op(tok: &ArithTok) -> bool {
    matches!(
        tok,
        ArithTok::Eq
            | ArithTok::PlusEq
            | ArithTok::MinusEq
            | ArithTok::StarEq
            | ArithTok::SlashEq
            | ArithTok::PercentEq
            | ArithTok::ShlEq
            | ArithTok::ShrEq
            | ArithTok::AmpEq
            | ArithTok::CaretEq
            | ArithTok::PipeEq
    )
}

fn bin_prec(tok: &ArithTok) -> Option<u8> {
    Some(match tok {
        ArithTok::Pipe => 0,
        ArithTok::Caret => 1,
        ArithTok::Amp => 2,
        ArithTok::EqEq | ArithTok::BangEq => 3,
        ArithTok::Lt | ArithTok::Le | ArithTok::Gt | ArithTok::Ge => 4,
        ArithTok::Shl | ArithTok::Shr => 5,
        ArithTok::Plus | ArithTok::Minus => 6,
        ArithTok::Star | ArithTok::Slash | ArithTok::Percent => 7,
        _ => return None,
    })
}

fn apply_bin_op(lhs: i64, op: &ArithTok, rhs: i64) -> Result<i64, String> {
    Ok(match op {
        ArithTok::Pipe => lhs | rhs,
        ArithTok::Caret => lhs ^ rhs,
        ArithTok::Amp => lhs & rhs,
        ArithTok::EqEq => i64::from(lhs == rhs),
        ArithTok::BangEq => i64::from(lhs != rhs),
        ArithTok::Lt => i64::from(lhs < rhs),
        ArithTok::Le => i64::from(lhs <= rhs),
        ArithTok::Gt => i64::from(lhs > rhs),
        ArithTok::Ge => i64::from(lhs >= rhs),
        ArithTok::Shl => lhs.wrapping_shl(rhs as u32),
        ArithTok::Shr => lhs.wrapping_shr(rhs as u32),
        ArithTok::Plus => lhs.wrapping_add(rhs),
        ArithTok::Minus => lhs.wrapping_sub(rhs),
        ArithTok::Star => lhs.wrapping_mul(rhs),
        ArithTok::Slash => safe_div(lhs, rhs)?,
        ArithTok::Percent => safe_rem(lhs, rhs)?,
        _ => unreachable!(),
    })
}
