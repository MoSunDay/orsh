//! Compound command parsing (`if`, `for`, C-style `for`, `while`, `until`, `case`, `{ }`, `( )`, `(( ))`, `[[ ]]`, `function`).

use crate::ast::{CaseArm, CaseTerm, Command, CompoundCommand, FuncDef};
use crate::lexer::TokenKind;
use crate::parser::cmd::{is_valid_func_name, is_valid_ident};
use crate::parser::{ParseError, Parser};

impl Parser {
    /// Parses a compound command or `function name [()] body` if the current token introduces one.
    pub(crate) fn try_parse_compound_or_func(&mut self) -> Result<Option<Command>, ParseError> {
        let line = self.current_line();
        match &self.peek().kind {
            TokenKind::LParen => {
                let body = self.parse_subshell()?;
                let redirs = self.parse_trailing_redirs()?;
                return Ok(Some(Command::Compound { body, redirs, line }));
            }
            TokenKind::ArithCmd(expr) => {
                let expr = expr.clone();
                self.advance();
                let redirs = self.parse_trailing_redirs()?;
                return Ok(Some(Command::Compound {
                    body: CompoundCommand::ArithCmd(expr),
                    redirs,
                    line,
                }));
            }
            TokenKind::Word(w) => {
                if w == "function" {
                    return Ok(Some(self.parse_function_keyword()?));
                }
                if w == "coproc" {
                    return Ok(Some(self.parse_coproc()?));
                }
                let body = match w.as_str() {
                    "if" => self.parse_if()?,
                    "for" | "select" => self.parse_for()?,
                    "while" => self.parse_while_until(false)?,
                    "until" => self.parse_while_until(true)?,
                    "case" => self.parse_case()?,
                    "{" => self.parse_brace_group()?,
                    "[[" => CompoundCommand::CondCmd(self.parse_cond_cmd()?),
                    _ => return Ok(None),
                };
                let redirs = self.parse_trailing_redirs()?;
                return Ok(Some(Command::Compound { body, redirs, line }));
            }
            _ => {}
        }
        Ok(None)
    }

    fn parse_coproc(&mut self) -> Result<Command, ParseError> {
        let line = self.current_line();
        self.advance();
        let mut name = "COPROC".to_owned();
        let command = if self.starts_compound_at(0) {
            self.parse_command()?
        } else if matches!(&self.peek().kind, TokenKind::Word(w) if is_valid_ident(w))
            && self.starts_compound_at(1)
        {
            if let TokenKind::Word(w) = self.advance().kind {
                name = w;
            }
            self.parse_command()?
        } else {
            self.parse_simple_or_func()?
        };
        Ok(Command::Compound {
            body: CompoundCommand::Coproc {
                name,
                command: Box::new(command),
            },
            redirs: Vec::new(),
            line,
        })
    }

    fn starts_compound_at(&self, offset: usize) -> bool {
        matches!(
            &self.peek_at(offset).kind,
            TokenKind::LParen | TokenKind::ArithCmd(_)
        ) || matches!(
            self.peek_at(offset).kind.as_word(),
            Some("if" | "for" | "select" | "while" | "until" | "case" | "{" | "[[")
        )
    }

    fn parse_subshell(&mut self) -> Result<CompoundCommand, ParseError> {
        self.advance(); // `(`
        let prog = self.parse_list_until(&[])?;
        self.skip_newlines();
        if !matches!(self.peek().kind, TokenKind::RParen) {
            return Err(if self.is_eof() {
                ParseError::Incomplete("expected `)` to close subshell".into())
            } else {
                ParseError::Syntax {
                    message: format!("expected `)`, found {:?}", self.peek().kind),
                    line: self.current_line(),
                }
            });
        }
        self.advance();
        Ok(CompoundCommand::Subshell(prog))
    }

    fn parse_brace_group(&mut self) -> Result<CompoundCommand, ParseError> {
        self.advance(); // `{`
        self.brace_depth += 1;
        let res = self.parse_list_until(&["}"]);
        self.brace_depth -= 1;
        let prog = res?;
        self.expect_word("}")?;
        Ok(CompoundCommand::BraceGroup(prog))
    }

    fn parse_if(&mut self) -> Result<CompoundCommand, ParseError> {
        self.advance(); // `if`
        let mut branches = Vec::new();
        let cond = self.parse_list_until(&["then"])?;
        self.expect_word("then")?;
        let then_body = self.parse_list_until(&["elif", "else", "fi"])?;
        branches.push((cond, then_body));

        while self.is_word("elif") {
            self.advance();
            let c = self.parse_list_until(&["then"])?;
            self.expect_word("then")?;
            let b = self.parse_list_until(&["elif", "else", "fi"])?;
            branches.push((c, b));
        }

        let else_branch = if self.is_word("else") {
            self.advance();
            Some(self.parse_list_until(&["fi"])?)
        } else {
            None
        };
        self.expect_word("fi")?;
        Ok(CompoundCommand::If {
            branches,
            else_branch,
        })
    }

    fn parse_for(&mut self) -> Result<CompoundCommand, ParseError> {
        self.advance(); // `for`
        if let TokenKind::ArithCmd(header) = self.peek().kind.clone() {
            self.advance();
            let (init, cond, step) = split_cfor_header(&header, self.current_line())?;
            if matches!(self.peek().kind, TokenKind::Semi | TokenKind::Newline) {
                self.advance();
            }
            self.skip_newlines();
            let body = self.parse_loop_body()?;
            return Ok(CompoundCommand::CFor {
                init,
                cond,
                step,
                body,
            });
        }

        let var = match self.peek().kind.clone() {
            TokenKind::Word(w) if is_valid_ident(&w) => {
                self.advance();
                w
            }
            TokenKind::Eof => return Err(ParseError::Incomplete("expected loop variable".into())),
            other => {
                return Err(ParseError::Syntax {
                    message: format!("invalid `for` identifier: {other:?}"),
                    line: self.current_line(),
                });
            }
        };

        self.skip_newlines();
        let words = if self.is_word("in") {
            self.advance();
            let mut list = Vec::new();
            while let TokenKind::Word(w) = &self.peek().kind {
                list.push(w.clone());
                self.advance();
            }
            if matches!(self.peek().kind, TokenKind::Semi | TokenKind::Newline) {
                self.advance();
            }
            Some(list)
        } else {
            if matches!(self.peek().kind, TokenKind::Semi | TokenKind::Newline) {
                self.advance();
            }
            None
        };

        self.skip_newlines();
        let body = self.parse_loop_body()?;
        Ok(CompoundCommand::For { var, words, body })
    }

    fn parse_loop_body(&mut self) -> Result<crate::ast::Program, ParseError> {
        if self.is_word("{") {
            self.advance();
            self.brace_depth += 1;
            let res = self.parse_list_until(&["}"]);
            self.brace_depth -= 1;
            let body = res?;
            self.expect_word("}")?;
            return Ok(body);
        }
        self.expect_word("do")?;
        let body = self.parse_list_until(&["done"])?;
        self.expect_word("done")?;
        Ok(body)
    }

    fn parse_while_until(&mut self, is_until: bool) -> Result<CompoundCommand, ParseError> {
        self.advance();
        let cond = self.parse_list_until(&["do"])?;
        self.expect_word("do")?;
        let body = self.parse_list_until(&["done"])?;
        self.expect_word("done")?;
        Ok(if is_until {
            CompoundCommand::Until { cond, body }
        } else {
            CompoundCommand::While { cond, body }
        })
    }

    fn parse_case(&mut self) -> Result<CompoundCommand, ParseError> {
        self.advance(); // `case`
        let word = match self.peek().kind.clone() {
            TokenKind::Word(w) => {
                self.advance();
                w
            }
            TokenKind::Eof => return Err(ParseError::Incomplete("expected `case` word".into())),
            other => {
                return Err(ParseError::Syntax {
                    message: format!("expected word after `case`, found {other:?}"),
                    line: self.current_line(),
                });
            }
        };
        self.expect_word("in")?;

        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_word("esac") {
                self.advance();
                break;
            }
            if self.is_eof() {
                return Err(ParseError::Incomplete("expected `esac`".into()));
            }
            if matches!(self.peek().kind, TokenKind::LParen) {
                self.advance();
            }
            let mut patterns = Vec::new();
            loop {
                match self.peek().kind.clone() {
                    TokenKind::Word(p) => {
                        self.advance();
                        patterns.push(p);
                    }
                    other => {
                        return Err(ParseError::Syntax {
                            message: format!("expected case pattern, found {other:?}"),
                            line: self.current_line(),
                        });
                    }
                }
                if matches!(self.peek().kind, TokenKind::Pipe) {
                    self.advance();
                } else {
                    break;
                }
            }
            if !matches!(self.peek().kind, TokenKind::RParen) {
                return Err(if self.is_eof() {
                    ParseError::Incomplete("expected `)` after case pattern".into())
                } else {
                    ParseError::Syntax {
                        message: format!("expected `)`, found {:?}", self.peek().kind),
                        line: self.current_line(),
                    }
                });
            }
            self.advance(); // `)`
            let body = self.parse_list_until(&["esac"])?;
            let term = match self.peek().kind {
                TokenKind::DSemi => {
                    self.advance();
                    CaseTerm::Break
                }
                TokenKind::SemiAnd => {
                    self.advance();
                    CaseTerm::Fallthrough
                }
                TokenKind::DSemiAnd => {
                    self.advance();
                    CaseTerm::Continue
                }
                _ => CaseTerm::Break,
            };
            arms.push(CaseArm {
                patterns,
                body,
                term,
            });
        }
        Ok(CompoundCommand::Case { word, arms })
    }

    fn parse_function_keyword(&mut self) -> Result<Command, ParseError> {
        self.advance(); // `function`
        let name = match self.peek().kind.clone() {
            TokenKind::Word(w) if is_valid_func_name(&w) => {
                self.advance();
                w
            }
            other => {
                return Err(ParseError::Syntax {
                    message: format!("invalid function name: {other:?}"),
                    line: self.current_line(),
                });
            }
        };
        if matches!(self.peek().kind, TokenKind::LParen)
            && matches!(self.peek_at(1).kind, TokenKind::RParen)
        {
            self.advance();
            self.advance();
        }
        self.skip_newlines();
        let body = self.parse_command()?;
        Ok(Command::FuncDef(FuncDef {
            name,
            body: Box::new(body),
        }))
    }
}

fn split_cfor_header(header: &str, line: usize) -> Result<(String, String, String), ParseError> {
    let mut parts = Vec::with_capacity(3);
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut in_sq = false;
    let mut in_dq = false;
    let mut prev_bs = false;

    for ch in header.chars() {
        if prev_bs {
            cur.push(ch);
            prev_bs = false;
            continue;
        }
        match ch {
            '\\' if !in_sq => {
                cur.push(ch);
                prev_bs = true;
            }
            '\'' if !in_dq => {
                in_sq = !in_sq;
                cur.push(ch);
            }
            '"' if !in_sq => {
                in_dq = !in_dq;
                cur.push(ch);
            }
            '(' if !in_sq && !in_dq => {
                depth += 1;
                cur.push(ch);
            }
            ')' if !in_sq && !in_dq => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ';' if !in_sq && !in_dq && depth == 0 && parts.len() < 2 => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    parts.push(cur);
    if parts.len() != 3 {
        return Err(ParseError::Syntax {
            message: "expected 3 `;`-separated expressions in `for (( ... ))`".into(),
            line,
        });
    }
    Ok((
        parts[0].trim().to_owned(),
        parts[1].trim().to_owned(),
        parts[2].trim().to_owned(),
    ))
}
