//! Recursive-descent compiler from arithmetic tokens to `ArithNode` IR.

use crate::exec::fast_arith::{ArithNode, AssignOp, BinOp, IntSlotTable, Tok, UnOp};

pub(crate) fn parse_tokens(toks: &[Tok<'_>], slots: &mut IntSlotTable) -> Option<ArithNode> {
    let mut p = Parser {
        toks,
        pos: 0,
        slots,
    };
    let node = p.parse_comma()?;
    (p.pos == toks.len()).then_some(node)
}

struct Parser<'a, 's> {
    toks: &'a [Tok<'a>],
    pos: usize,
    slots: &'s mut IntSlotTable,
}

impl<'a> Parser<'a, '_> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.toks.get(self.pos).copied()
    }

    fn eat_op(&mut self, op: &'static str) -> bool {
        if self.peek() == Some(Tok::Op(op)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_comma(&mut self) -> Option<ArithNode> {
        let first = self.parse_assign()?;
        if !self.eat_op(",") {
            return Some(first);
        }
        let mut items = vec![first];
        loop {
            items.push(self.parse_assign()?);
            if !self.eat_op(",") {
                break;
            }
        }
        Some(ArithNode::Comma(items))
    }

    fn parse_assign(&mut self) -> Option<ArithNode> {
        if let Some(Tok::Ident(name)) = self.peek() {
            if let Some(Tok::Op(op_s)) = self.toks.get(self.pos + 1).copied() {
                let aop = match op_s {
                    "=" => Some(AssignOp::Set),
                    "+=" => Some(AssignOp::Add),
                    "-=" => Some(AssignOp::Sub),
                    "*=" => Some(AssignOp::Mul),
                    "/=" => Some(AssignOp::Div),
                    "%=" => Some(AssignOp::Rem),
                    "<<=" => Some(AssignOp::Shl),
                    ">>=" => Some(AssignOp::Shr),
                    "&=" => Some(AssignOp::BitAnd),
                    "^=" => Some(AssignOp::BitXor),
                    "|=" => Some(AssignOp::BitOr),
                    _ => None,
                };
                if let Some(op) = aop {
                    self.pos += 2;
                    let id = self.slots.intern(name);
                    let rhs = self.parse_assign()?;
                    return Some(ArithNode::Assign(id, op, Box::new(rhs)));
                }
            }
        }
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Option<ArithNode> {
        let cond = self.parse_log_or()?;
        if self.eat_op("?") {
            let t = self.parse_comma()?;
            if !self.eat_op(":") {
                return None;
            }
            let e = self.parse_ternary()?;
            return Some(ArithNode::Ternary(Box::new(cond), Box::new(t), Box::new(e)));
        }
        Some(cond)
    }

    fn parse_log_or(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_log_and()?;
        while self.eat_op("||") {
            lhs = ArithNode::Bin(BinOp::LogOr, Box::new(lhs), Box::new(self.parse_log_and()?));
        }
        Some(lhs)
    }

    fn parse_log_and(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_bitor()?;
        while self.eat_op("&&") {
            lhs = ArithNode::Bin(BinOp::LogAnd, Box::new(lhs), Box::new(self.parse_bitor()?));
        }
        Some(lhs)
    }

    fn parse_bitor(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_bitxor()?;
        while self.eat_op("|") {
            lhs = ArithNode::Bin(BinOp::BitOr, Box::new(lhs), Box::new(self.parse_bitxor()?));
        }
        Some(lhs)
    }

    fn parse_bitxor(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_bitand()?;
        while self.eat_op("^") {
            lhs = ArithNode::Bin(BinOp::BitXor, Box::new(lhs), Box::new(self.parse_bitand()?));
        }
        Some(lhs)
    }

    fn parse_bitand(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_eq()?;
        while self.eat_op("&") {
            lhs = ArithNode::Bin(BinOp::BitAnd, Box::new(lhs), Box::new(self.parse_eq()?));
        }
        Some(lhs)
    }

    fn parse_eq(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_rel()?;
        loop {
            let op = if self.eat_op("==") {
                BinOp::Eq
            } else if self.eat_op("!=") {
                BinOp::Ne
            } else {
                break;
            };
            lhs = ArithNode::Bin(op, Box::new(lhs), Box::new(self.parse_rel()?));
        }
        Some(lhs)
    }

    fn parse_rel(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = if self.eat_op("<") {
                BinOp::Lt
            } else if self.eat_op("<=") {
                BinOp::Le
            } else if self.eat_op(">") {
                BinOp::Gt
            } else if self.eat_op(">=") {
                BinOp::Ge
            } else {
                break;
            };
            lhs = ArithNode::Bin(op, Box::new(lhs), Box::new(self.parse_shift()?));
        }
        Some(lhs)
    }

    fn parse_shift(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.eat_op("<<") {
                BinOp::Shl
            } else if self.eat_op(">>") {
                BinOp::Shr
            } else {
                break;
            };
            lhs = ArithNode::Bin(op, Box::new(lhs), Box::new(self.parse_add()?));
        }
        Some(lhs)
    }

    fn parse_add(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.eat_op("+") {
                BinOp::Add
            } else if self.eat_op("-") {
                BinOp::Sub
            } else {
                break;
            };
            lhs = ArithNode::Bin(op, Box::new(lhs), Box::new(self.parse_mul()?));
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<ArithNode> {
        let mut lhs = self.parse_pow()?;
        loop {
            let op = if self.eat_op("*") {
                BinOp::Mul
            } else if self.eat_op("/") {
                BinOp::Div
            } else if self.eat_op("%") {
                BinOp::Rem
            } else {
                break;
            };
            lhs = ArithNode::Bin(op, Box::new(lhs), Box::new(self.parse_pow()?));
        }
        Some(lhs)
    }

    fn parse_pow(&mut self) -> Option<ArithNode> {
        let lhs = self.parse_unary()?;
        if self.eat_op("**") {
            return Some(ArithNode::Bin(
                BinOp::Pow,
                Box::new(lhs),
                Box::new(self.parse_pow()?),
            ));
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<ArithNode> {
        if self.eat_op("++") {
            if let Some(Tok::Ident(name)) = self.peek() {
                self.pos += 1;
                return Some(ArithNode::PreInc(self.slots.intern(name)));
            }
            return None;
        }
        if self.eat_op("--") {
            if let Some(Tok::Ident(name)) = self.peek() {
                self.pos += 1;
                return Some(ArithNode::PreDec(self.slots.intern(name)));
            }
            return None;
        }
        if self.eat_op("-") {
            return Some(ArithNode::Unary(UnOp::Neg, Box::new(self.parse_unary()?)));
        }
        if self.eat_op("+") {
            return Some(ArithNode::Unary(UnOp::Pos, Box::new(self.parse_unary()?)));
        }
        if self.eat_op("~") {
            return Some(ArithNode::Unary(
                UnOp::BitNot,
                Box::new(self.parse_unary()?),
            ));
        }
        if self.eat_op("!") {
            return Some(ArithNode::Unary(
                UnOp::LogNot,
                Box::new(self.parse_unary()?),
            ));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Option<ArithNode> {
        match self.peek()? {
            Tok::Num(v) => {
                self.pos += 1;
                Some(ArithNode::Lit(v))
            }
            Tok::Ident(name) => {
                self.pos += 1;
                let id = self.slots.intern(name);
                if self.eat_op("++") {
                    Some(ArithNode::PostInc(id))
                } else if self.eat_op("--") {
                    Some(ArithNode::PostDec(id))
                } else {
                    Some(ArithNode::Var(id))
                }
            }
            Tok::Op("(") => {
                self.pos += 1;
                let inner = self.parse_comma()?;
                if !self.eat_op(")") {
                    return None;
                }
                Some(inner)
            }
            _ => None,
        }
    }
}
