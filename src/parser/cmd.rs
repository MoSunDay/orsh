//! Simple commands, assignments (scalar & array), redirections, and function definitions.

use crate::ast::{
    ArrayItem, AssignValue, Assignment, Command, FuncDef, HereDocData, Redir, RedirTarget,
    SimpleCommand,
};
use crate::lexer::TokenKind;
use crate::parser::{ParseError, Parser};

impl Parser {
    /// Parses a simple command or `name() compound` function definition.
    pub(crate) fn parse_simple_or_func(&mut self) -> Result<Command, ParseError> {
        // Check `name() { ... }` form before consuming as simple command.
        if let TokenKind::Word(name) = &self.peek().kind {
            if matches!(self.peek_at(1).kind, TokenKind::LParen)
                && matches!(self.peek_at(2).kind, TokenKind::RParen)
                && is_valid_func_name(name)
            {
                let func_name = name.clone();
                self.advance();
                self.advance();
                self.advance();
                self.skip_newlines();
                let body = self.parse_command()?;
                return Ok(Command::FuncDef(FuncDef {
                    name: func_name,
                    body: Box::new(body),
                }));
            }
        }

        let line = self.current_line();
        let mut assigns = Vec::new();
        let mut words: Vec<String> = Vec::new();
        let mut redirs = Vec::new();

        loop {
            if let Some(r) = self.try_parse_redir()? {
                redirs.push(r);
                continue;
            }
            let word_opt = match &self.peek().kind {
                TokenKind::Word(w) => Some(w.clone()),
                _ => None,
            };
            if let Some(w) = word_opt {
                if self.brace_depth > 0 && w == "}" && self.next_is_brace_close_boundary() {
                    break;
                }
                if words.is_empty() {
                    if let Some(assign) = self.try_parse_assignment()? {
                        assigns.push(assign);
                        continue;
                    }
                } else if is_decl_builtin(&words[0])
                    && matches!(self.peek_at(1).kind, TokenKind::LParen)
                    && (w.ends_with('=') || w.ends_with("+="))
                {
                    let combined = self.collect_inline_array_arg()?;
                    words.push(combined);
                    continue;
                }
                self.advance();
                words.push(w);
            } else {
                break;
            }
        }

        if assigns.is_empty() && words.is_empty() && redirs.is_empty() {
            return Err(ParseError::Syntax {
                message: format!("unexpected token {:?}", self.peek().kind),
                line,
            });
        }

        Ok(Command::Simple(SimpleCommand {
            assigns,
            words,
            redirs,
            line,
        }))
    }

    fn next_is_brace_close_boundary(&self) -> bool {
        matches!(
            self.peek_at(1).kind,
            TokenKind::Eof
                | TokenKind::Newline
                | TokenKind::Semi
                | TokenKind::Amp
                | TokenKind::AndIf
                | TokenKind::OrIf
                | TokenKind::Pipe
                | TokenKind::PipeAnd
                | TokenKind::RParen
                | TokenKind::DSemi
                | TokenKind::SemiAnd
                | TokenKind::DSemiAnd
        )
    }

    fn collect_inline_array_arg(&mut self) -> Result<String, ParseError> {
        let mut out = match self.advance().kind {
            TokenKind::Word(w) => w,
            _ => unreachable!(),
        };
        // Consume `(`
        self.advance();
        out.push('(');
        let mut first = true;
        loop {
            self.skip_newlines();
            match &self.peek().kind {
                TokenKind::RParen => {
                    self.advance();
                    out.push(')');
                    break;
                }
                TokenKind::Eof => {
                    return Err(ParseError::Incomplete(
                        "unclosed array literal in declaration".into(),
                    ));
                }
                TokenKind::Word(w) => {
                    if !first {
                        out.push(' ');
                    }
                    first = false;
                    out.push_str(w);
                    self.advance();
                }
                other => {
                    return Err(ParseError::Syntax {
                        message: format!("unexpected token in array literal: {other:?}"),
                        line: self.current_line(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Parses a leading `name=val`, `name+=val`, `name[idx]=val`, or `name=(...)` assignment.
    fn try_parse_assignment(&mut self) -> Result<Option<Assignment>, ParseError> {
        let TokenKind::Word(raw) = &self.peek().kind else {
            return Ok(None);
        };
        let Some((name, index, append, rhs)) = split_assignment(raw) else {
            return Ok(None);
        };

        // Array literal: `name=(...)` or `name+=(...)`
        if rhs.is_empty() && index.is_none() && matches!(self.peek_at(1).kind, TokenKind::LParen) {
            self.advance(); // consume `name=`
            self.advance(); // consume `(`
            let mut elems = Vec::new();
            loop {
                self.skip_newlines();
                match &self.peek().kind {
                    TokenKind::RParen => {
                        self.advance();
                        break;
                    }
                    TokenKind::Eof => {
                        return Err(ParseError::Incomplete("unclosed array assignment".into()));
                    }
                    TokenKind::Word(w) => {
                        let w = w.clone();
                        self.advance();
                        if let Some((k, v, item_append)) = split_keyed_array_item(&w) {
                            elems.push(ArrayItem::Keyed {
                                key: k,
                                value: v,
                                append: item_append,
                            });
                        } else {
                            elems.push(ArrayItem::Word(w));
                        }
                    }
                    other => {
                        let msg = format!(
                            "line {}: syntax error near unexpected token `{other:?}'",
                            self.current_line()
                        );
                        while !matches!(
                            self.peek().kind,
                            TokenKind::RParen | TokenKind::Newline | TokenKind::Eof
                        ) {
                            self.advance();
                        }
                        if matches!(self.peek().kind, TokenKind::RParen) {
                            self.advance();
                        }
                        return Ok(Some(Assignment {
                            name,
                            index: None,
                            append,
                            value: AssignValue::Invalid(msg),
                        }));
                    }
                }
            }
            return Ok(Some(Assignment {
                name,
                index: None,
                append,
                value: AssignValue::Array(elems),
            }));
        }

        self.advance();
        Ok(Some(Assignment {
            name,
            index,
            append,
            value: AssignValue::Scalar(rhs),
        }))
    }

    /// Parses zero or more trailing redirections (used after compound commands).
    pub(crate) fn parse_trailing_redirs(&mut self) -> Result<Vec<Redir>, ParseError> {
        let mut redirs = Vec::new();
        while let Some(r) = self.try_parse_redir()? {
            redirs.push(r);
        }
        Ok(redirs)
    }

    /// Attempts to parse a single redirection (`[fd|{var}] op target`).
    pub(crate) fn try_parse_redir(&mut self) -> Result<Option<Redir>, ParseError> {
        let target = match &self.peek().kind {
            TokenKind::IoNumber(fd) if matches!(self.peek_at(1).kind, TokenKind::Redir(_)) => {
                let fd = *fd;
                self.advance();
                RedirTarget::Fd(fd)
            }
            TokenKind::IoVarName(v) if matches!(self.peek_at(1).kind, TokenKind::Redir(_)) => {
                let v = v.clone();
                self.advance();
                RedirTarget::VarFd(v)
            }
            TokenKind::Redir(_) => RedirTarget::Default,
            _ => return Ok(None),
        };

        let TokenKind::Redir(op) = self.advance().kind else {
            unreachable!()
        };

        let word = match self.peek().kind.clone() {
            TokenKind::Word(w) => {
                self.advance();
                w
            }
            TokenKind::Eof => {
                return Err(ParseError::Syntax {
                    message: "expected redirection target, found EOF".into(),
                    line: self.current_line(),
                });
            }
            other => {
                return Err(ParseError::Syntax {
                    message: format!("expected redirection target, found {other:?}"),
                    line: self.current_line(),
                });
            }
        };

        let heredoc = match self.peek().kind.clone() {
            TokenKind::HereDocBody { content, quoted } => {
                self.advance();
                Some(HereDocData { content, quoted })
            }
            _ => None,
        };

        Ok(Some(Redir {
            target,
            op,
            word,
            heredoc,
        }))
    }
}

pub(crate) fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn is_valid_func_name(s: &str) -> bool {
    !s.is_empty()
        && !matches!(
            s,
            "if" | "then"
                | "elif"
                | "else"
                | "fi"
                | "for"
                | "while"
                | "until"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "{"
                | "}"
                | "[["
                | "]]"
                | "!"
        )
        && !s.contains('=')
        && !s.contains('/')
}

fn is_decl_builtin(cmd: &str) -> bool {
    matches!(cmd, "declare" | "typeset" | "local" | "export" | "readonly")
}

/// Splits `name=val`, `name+=val`, `name[idx]=val`, `name[idx]+=val`.
pub fn split_assignment(word: &str) -> Option<(String, Option<String>, bool, String)> {
    let bytes = word.as_bytes();
    let mut i = 0;
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let name = word[..i].to_owned();
    let index = if i < bytes.len() && bytes[i] == b'[' {
        let idx_start = i + 1;
        let mut depth = 1usize;
        i += 1;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'[' {
                depth += 1;
            } else if bytes[i] == b']' {
                depth -= 1;
            }
            i += 1;
        }
        if depth != 0 {
            return None;
        }
        Some(word[idx_start..i - 1].to_owned())
    } else {
        None
    };

    let (append, rhs_start) = if word[i..].starts_with("+=") {
        (true, i + 2)
    } else if word[i..].starts_with('=') {
        (false, i + 1)
    } else {
        return None;
    };

    Some((name, index, append, word[rhs_start..].to_owned()))
}

fn split_keyed_array_item(word: &str) -> Option<(String, String, bool)> {
    if !word.starts_with('[') {
        return None;
    }
    let bytes = word.as_bytes();
    let mut i = 1;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth -= 1;
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    if word[i..].starts_with("+=") {
        return Some((word[1..i - 1].to_owned(), word[i + 2..].to_owned(), true));
    }
    if bytes.get(i) == Some(&b'=') {
        return Some((word[1..i - 1].to_owned(), word[i + 1..].to_owned(), false));
    }
    None
}
