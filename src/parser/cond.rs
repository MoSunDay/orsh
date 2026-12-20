//! Parser for Bash `[[ ... ]]` conditional expressions.

use crate::ast::CondExpr;
use crate::lexer::TokenKind;
use crate::parser::{ParseError, Parser};

impl Parser {
    pub(crate) fn parse_cond_cmd(&mut self) -> Result<CondExpr, ParseError> {
        self.advance(); // `[[`
        self.skip_newlines();
        let expr = self.parse_cond_or()?;
        self.skip_newlines();
        if !self.is_word("]]") {
            return Err(if self.is_eof() {
                ParseError::Incomplete("expected `]]`".into())
            } else {
                ParseError::Syntax {
                    message: format!("expected `]]`, found {:?}", self.peek().kind),
                    line: self.current_line(),
                }
            });
        }
        self.advance();
        Ok(expr)
    }

    fn parse_cond_or(&mut self) -> Result<CondExpr, ParseError> {
        let mut left = self.parse_cond_and()?;
        loop {
            self.skip_newlines();
            if matches!(self.peek().kind, TokenKind::OrIf) {
                self.advance();
                self.skip_newlines();
                let right = self.parse_cond_and()?;
                left = CondExpr::Or(Box::new(left), Box::new(right));
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_cond_and(&mut self) -> Result<CondExpr, ParseError> {
        let mut left = self.parse_cond_not()?;
        loop {
            self.skip_newlines();
            if matches!(self.peek().kind, TokenKind::AndIf) {
                self.advance();
                self.skip_newlines();
                let right = self.parse_cond_not()?;
                left = CondExpr::And(Box::new(left), Box::new(right));
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_cond_not(&mut self) -> Result<CondExpr, ParseError> {
        self.skip_newlines();
        if self.is_word("!") {
            self.advance();
            let inner = self.parse_cond_not()?;
            return Ok(CondExpr::Not(Box::new(inner)));
        }
        self.parse_cond_primary()
    }

    fn parse_cond_primary(&mut self) -> Result<CondExpr, ParseError> {
        self.skip_newlines();
        if matches!(self.peek().kind, TokenKind::LParen) {
            self.advance();
            let inner = self.parse_cond_or()?;
            self.skip_newlines();
            if !matches!(self.peek().kind, TokenKind::RParen) {
                return Err(if self.is_eof() {
                    ParseError::Incomplete("expected `)` inside `[[ ... ]]`".into())
                } else {
                    ParseError::Syntax {
                        message: format!("expected `)`, found {:?}", self.peek().kind),
                        line: self.current_line(),
                    }
                });
            }
            self.advance();
            return Ok(inner);
        }

        let first = self.consume_cond_word()?;

        // Check unary operator (`-f x`, `-z x`, `-n x`, `-v x`, `-o opt`, etc.)
        if is_unary_cond_op(&first) && !self.is_cond_terminator() {
            let arg = self.consume_cond_word()?;
            return Ok(CondExpr::Unary { op: first, arg });
        }

        // Check binary operator (`==`, `=`, `!=`, `=~`, `<`, `>`, `-eq`, ...)
        if let Some(op) = self.try_consume_binary_cond_op() {
            let right = if op == "=~" {
                self.consume_regex_rhs()?
            } else {
                self.consume_cond_word()?
            };
            return Ok(CondExpr::Binary {
                left: first,
                op,
                right,
            });
        }

        Ok(CondExpr::Word(first))
    }

    fn is_cond_terminator(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Eof | TokenKind::AndIf | TokenKind::OrIf | TokenKind::RParen
        ) || self.is_word("]]")
    }

    fn try_consume_binary_cond_op(&mut self) -> Option<String> {
        match &self.peek().kind {
            TokenKind::Redir(crate::lexer::RedirOp::Input) => {
                self.advance();
                Some("<".into())
            }
            TokenKind::Redir(crate::lexer::RedirOp::Output) => {
                self.advance();
                Some(">".into())
            }
            TokenKind::Word(w) if is_binary_cond_op(w) => {
                let op = w.clone();
                self.advance();
                Some(op)
            }
            _ => None,
        }
    }

    fn consume_cond_word(&mut self) -> Result<String, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Word(w) if w != "]]" => {
                self.advance();
                Ok(w)
            }
            TokenKind::Eof => Err(ParseError::Incomplete(
                "unexpected EOF inside `[[ ... ]]`".into(),
            )),
            other => Err(ParseError::Syntax {
                message: format!("expected operand inside `[[ ... ]]`, found {other:?}"),
                line: self.current_line(),
            }),
        }
    }

    /// Collects RHS of `[[ lhs =~ regex ]]`, preserving unquoted `(...)` and `|` regex tokens.
    fn consume_regex_rhs(&mut self) -> Result<String, ParseError> {
        let mut out = String::new();
        let mut paren_depth: usize = 0;
        let mut prev_end: Option<usize> = None;

        while !self.is_eof() {
            let tok = self.peek();
            if paren_depth == 0
                && (matches!(
                    tok.kind,
                    TokenKind::AndIf | TokenKind::OrIf | TokenKind::Newline
                ) || self.is_word("]]"))
            {
                break;
            }
            if paren_depth == 0 && matches!(tok.kind, TokenKind::RParen) {
                break;
            }
            if let Some(pe) = prev_end {
                if tok.span.start > pe {
                    if paren_depth == 0 {
                        break;
                    }
                    out.push(' ');
                }
            }
            prev_end = Some(tok.span.end);
            match tok.kind.clone() {
                TokenKind::Word(w) => {
                    self.advance();
                    out.push_str(&w);
                }
                TokenKind::LParen => {
                    self.advance();
                    paren_depth += 1;
                    out.push('(');
                }
                TokenKind::RParen => {
                    self.advance();
                    paren_depth = paren_depth.saturating_sub(1);
                    out.push(')');
                }
                TokenKind::Pipe => {
                    self.advance();
                    out.push('|');
                }
                TokenKind::Redir(crate::lexer::RedirOp::Input) => {
                    self.advance();
                    out.push('<');
                }
                TokenKind::Redir(crate::lexer::RedirOp::Output) => {
                    self.advance();
                    out.push('>');
                }
                other => {
                    return Err(ParseError::Syntax {
                        message: format!("unexpected token in regex RHS: {other:?}"),
                        line: self.current_line(),
                    });
                }
            }
        }
        if out.is_empty() {
            return Err(ParseError::Syntax {
                message: "expected regex pattern after `=~`".into(),
                line: self.current_line(),
            });
        }
        Ok(out)
    }
}

fn is_unary_cond_op(w: &str) -> bool {
    matches!(
        w,
        "-a" | "-b"
            | "-c"
            | "-d"
            | "-e"
            | "-f"
            | "-g"
            | "-h"
            | "-k"
            | "-n"
            | "-o"
            | "-p"
            | "-r"
            | "-s"
            | "-t"
            | "-u"
            | "-v"
            | "-w"
            | "-x"
            | "-z"
            | "-G"
            | "-L"
            | "-N"
            | "-O"
            | "-R"
            | "-S"
    )
}

fn is_binary_cond_op(w: &str) -> bool {
    matches!(
        w,
        "==" | "="
            | "!="
            | "=~"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-ef"
            | "-nt"
            | "-ot"
    )
}
