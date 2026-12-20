//! Zero-allocation compiled arithmetic IR, lexer, and register-file evaluator for hot loops.

use crate::exec::fast_arith_parse::parse_tokens;

#[derive(Debug, Clone, Copy)]
pub enum UnOp {
    Neg,
    Pos,
    BitNot,
    LogNot,
}

#[derive(Debug, Clone, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Shl,
    Shr,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    BitAnd,
    BitXor,
    BitOr,
    LogAnd,
    LogOr,
}

#[derive(Debug, Clone, Copy)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitXor,
    BitOr,
}

/// Pre-compiled integer expression referencing dense register indices `0..K`.
#[derive(Debug, Clone)]
pub enum ArithNode {
    Lit(i64),
    Var(usize),
    Unary(UnOp, Box<ArithNode>),
    PreInc(usize),
    PreDec(usize),
    PostInc(usize),
    PostDec(usize),
    Bin(BinOp, Box<ArithNode>, Box<ArithNode>),
    Ternary(Box<ArithNode>, Box<ArithNode>, Box<ArithNode>),
    Assign(usize, AssignOp, Box<ArithNode>),
    Comma(Vec<ArithNode>),
}

/// Symbol table mapping variable names to dense `usize` register slots.
#[derive(Debug, Default)]
pub struct IntSlotTable {
    pub names: Vec<String>,
}

impl IntSlotTable {
    pub fn intern(&mut self, name: &str) -> usize {
        if let Some(pos) = self.names.iter().position(|n| n == name) {
            return pos;
        }
        let id = self.names.len();
        self.names.push(name.to_owned());
        id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok<'a> {
    Num(i64),
    Ident(&'a str),
    Op(&'static str),
}

/// Compiles a plain Bash arithmetic string (no `$`/backticks/subscripts) into `ArithNode`.
pub fn compile_arith(src: &str, slots: &mut IntSlotTable) -> Option<ArithNode> {
    if src
        .bytes()
        .any(|b| matches!(b, b'$' | b'`' | b'"' | b'\'' | b'[' | b']' | b'\\'))
    {
        return None;
    }
    let toks = lex_fast_arith(src)?;
    if toks.is_empty() {
        return Some(ArithNode::Lit(0));
    }
    parse_tokens(&toks, slots)
}

/// Evaluates `node` directly against `regs` with zero heap allocations.
#[inline]
pub fn eval_node(node: &ArithNode, regs: &mut [i64]) -> Option<i64> {
    match node {
        ArithNode::Lit(v) => Some(*v),
        ArithNode::Var(id) => Some(regs[*id]),
        ArithNode::PreInc(id) => {
            regs[*id] = regs[*id].wrapping_add(1);
            Some(regs[*id])
        }
        ArithNode::PreDec(id) => {
            regs[*id] = regs[*id].wrapping_sub(1);
            Some(regs[*id])
        }
        ArithNode::PostInc(id) => {
            let old = regs[*id];
            regs[*id] = old.wrapping_add(1);
            Some(old)
        }
        ArithNode::PostDec(id) => {
            let old = regs[*id];
            regs[*id] = old.wrapping_sub(1);
            Some(old)
        }
        ArithNode::Unary(op, sub) => {
            let v = eval_node(sub, regs)?;
            Some(match op {
                UnOp::Neg => v.wrapping_neg(),
                UnOp::Pos => v,
                UnOp::BitNot => !v,
                UnOp::LogNot => i64::from(v == 0),
            })
        }
        ArithNode::Bin(BinOp::LogAnd, l, r) => {
            if eval_node(l, regs)? == 0 {
                Some(0)
            } else {
                Some(i64::from(eval_node(r, regs)? != 0))
            }
        }
        ArithNode::Bin(BinOp::LogOr, l, r) => {
            if eval_node(l, regs)? != 0 {
                Some(1)
            } else {
                Some(i64::from(eval_node(r, regs)? != 0))
            }
        }
        ArithNode::Bin(op, l, r) => {
            let a = eval_node(l, regs)?;
            let b = eval_node(r, regs)?;
            apply_bin(*op, a, b)
        }
        ArithNode::Ternary(c, t, e) => {
            if eval_node(c, regs)? != 0 {
                eval_node(t, regs)
            } else {
                eval_node(e, regs)
            }
        }
        ArithNode::Assign(id, op, rhs) => {
            let v = eval_node(rhs, regs)?;
            let res = match op {
                AssignOp::Set => v,
                AssignOp::Add => regs[*id].wrapping_add(v),
                AssignOp::Sub => regs[*id].wrapping_sub(v),
                AssignOp::Mul => regs[*id].wrapping_mul(v),
                AssignOp::Div => apply_bin(BinOp::Div, regs[*id], v)?,
                AssignOp::Rem => apply_bin(BinOp::Rem, regs[*id], v)?,
                AssignOp::Shl => regs[*id].wrapping_shl(v as u32),
                AssignOp::Shr => regs[*id].wrapping_shr(v as u32),
                AssignOp::BitAnd => regs[*id] & v,
                AssignOp::BitXor => regs[*id] ^ v,
                AssignOp::BitOr => regs[*id] | v,
            };
            regs[*id] = res;
            Some(res)
        }
        ArithNode::Comma(items) => {
            let mut last = 0;
            for it in items {
                last = eval_node(it, regs)?;
            }
            Some(last)
        }
    }
}

#[inline]
fn apply_bin(op: BinOp, a: i64, b: i64) -> Option<i64> {
    Some(match op {
        BinOp::Add => a.wrapping_add(b),
        BinOp::Sub => a.wrapping_sub(b),
        BinOp::Mul => a.wrapping_mul(b),
        BinOp::Div => (b != 0).then(|| a.wrapping_div(b))?,
        BinOp::Rem => (b != 0).then(|| a.wrapping_rem(b))?,
        BinOp::Pow => (b >= 0).then(|| a.wrapping_pow(b as u32))?,
        BinOp::Shl => a.wrapping_shl(b as u32),
        BinOp::Shr => a.wrapping_shr(b as u32),
        BinOp::Lt => i64::from(a < b),
        BinOp::Le => i64::from(a <= b),
        BinOp::Gt => i64::from(a > b),
        BinOp::Ge => i64::from(a >= b),
        BinOp::Eq => i64::from(a == b),
        BinOp::Ne => i64::from(a != b),
        BinOp::BitAnd => a & b,
        BinOp::BitXor => a ^ b,
        BinOp::BitOr => a | b,
        BinOp::LogAnd | BinOp::LogOr => unreachable!(),
    })
}

fn lex_fast_arith(src: &str) -> Option<Vec<Tok<'_>>> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::with_capacity(16);
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i].is_ascii_digit() {
            let start = i;
            if b[i] == b'0' && i + 1 < b.len() && (b[i + 1] == b'x' || b[i + 1] == b'X') {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                out.push(Tok::Num(i64::from_str_radix(&src[start + 2..i], 16).ok()?));
            } else {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i < b.len() && b[i] == b'#' {
                    return None;
                }
                let n = if b[start] == b'0' && i > start + 1 {
                    i64::from_str_radix(&src[start + 1..i], 8).ok()?
                } else {
                    src[start..i].parse::<i64>().ok()?
                };
                out.push(Tok::Num(n));
            }
            continue;
        }
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(&src[start..i]));
            continue;
        }
        let rest = &src[i..];
        let matched = [
            "<<=", ">>=", "++", "--", "**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=",
            "-=", "*=", "/=", "%=", "&=", "^=", "|=", "+", "-", "*", "/", "%", "<", ">", "&", "^",
            "|", "~", "!", "=", "?", ":", ",", "(", ")",
        ]
        .into_iter()
        .find(|&op| rest.starts_with(op))?;
        out.push(Tok::Op(matched));
        i += matched.len();
    }
    Some(out)
}
