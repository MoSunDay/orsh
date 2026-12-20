//! Recursive-descent parser for Bash-aligned shell syntax.

pub mod cmd;
pub mod compound;
pub mod cond;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;

use std::collections::HashMap;

use crate::ast::{AndOrList, Command, ListItem, LogicOp, PipeSegment, Pipeline, Program};
use crate::lexer::{
    tokenize, tokenize_eof, tokenize_with_aliases, tokenize_with_aliases_eof, LexError, Token,
    TokenKind,
};

/// Parser error distinguishing incomplete multi-line input from hard syntax errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Incomplete(String),
    Syntax { message: String, line: usize },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Incomplete(msg) => write!(f, "unexpected EOF: {msg}"),
            ParseError::Syntax { message, line } => {
                write!(f, "syntax error near line {line}: {message}")
            }
        }
    }
}

impl From<LexError> for ParseError {
    fn from(err: LexError) -> Self {
        match err {
            LexError::Incomplete(r) => ParseError::Incomplete(format!("{r:?}")),
            LexError::Syntax { message, line } => ParseError::Syntax { message, line },
        }
    }
}

/// Parses a complete shell program string without alias expansion (strict here-doc mode).
pub fn parse_str(input: &str) -> Result<Program, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = Parser::new(tokens);
    parser.parse_top_level()
}

/// Parses a shell program allowing EOF-terminated here-documents (non-interactive scripts/`$(...)`).
pub fn parse_str_eof(input: &str) -> Result<Program, ParseError> {
    let tokens = tokenize_eof(input)?;
    let mut parser = Parser::new(tokens);
    parser.parse_top_level()
}

/// Parses a shell program string with command-position alias expansion (strict here-doc mode).
pub fn parse_str_with_aliases(
    input: &str,
    aliases: &HashMap<String, String>,
) -> Result<Program, ParseError> {
    let tokens = tokenize_with_aliases(input, aliases)?;
    let mut parser = Parser::new(tokens);
    parser.parse_top_level()
}

/// Parses a shell program with alias expansion and EOF-terminated here-documents.
pub fn parse_str_with_aliases_eof(
    input: &str,
    aliases: &HashMap<String, String>,
) -> Result<Program, ParseError> {
    let tokens = tokenize_with_aliases_eof(input, aliases)?;
    let mut parser = Parser::new(tokens);
    parser.parse_top_level()
}

pub(crate) struct Parser {
    pub(crate) tokens: Vec<Token>,
    pub(crate) pos: usize,
    pub(crate) brace_depth: usize,
}

impl Parser {
    pub(crate) fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            brace_depth: 0,
        }
    }

    pub(crate) fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    pub(crate) fn peek_at(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    pub(crate) fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    pub(crate) fn current_line(&self) -> usize {
        self.peek().span.line
    }

    pub(crate) fn skip_newlines(&mut self) {
        while matches!(self.peek().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    pub(crate) fn is_word(&self, expected: &str) -> bool {
        self.peek().kind.as_word() == Some(expected)
    }

    pub(crate) fn is_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(crate) fn expect_word(&mut self, expected: &str) -> Result<(), ParseError> {
        self.skip_newlines();
        if self.is_word(expected) {
            self.advance();
            Ok(())
        } else if self.is_eof() {
            Err(ParseError::Incomplete(format!("expected `{expected}`")))
        } else {
            Err(ParseError::Syntax {
                message: format!("expected `{expected}`, found {:?}", self.peek().kind),
                line: self.current_line(),
            })
        }
    }

    pub(crate) fn parse_top_level(&mut self) -> Result<Program, ParseError> {
        let prog = self.parse_list_until(&[])?;
        self.skip_newlines();
        if !self.is_eof() {
            return Err(ParseError::Syntax {
                message: format!("unexpected token {:?}", self.peek().kind),
                line: self.current_line(),
            });
        }
        Ok(prog)
    }

    /// Parses a sequence of list items until one of `stop_words`, `)`, case terminators, or EOF.
    pub(crate) fn parse_list_until(&mut self, stop_words: &[&str]) -> Result<Program, ParseError> {
        let mut items = Vec::new();
        loop {
            while matches!(self.peek().kind, TokenKind::Newline | TokenKind::Semi) {
                self.advance();
            }
            if self.is_list_stop(stop_words) {
                break;
            }
            let list = self.parse_and_or()?;
            let background = match self.peek().kind {
                TokenKind::Amp => {
                    self.advance();
                    true
                }
                TokenKind::Semi | TokenKind::Newline => {
                    self.advance();
                    false
                }
                _ if self.is_list_stop(stop_words) => false,
                _ => {
                    return Err(ParseError::Syntax {
                        message: format!("unexpected token {:?}", self.peek().kind),
                        line: self.current_line(),
                    });
                }
            };
            items.push(ListItem { list, background });
        }
        Ok(Program { items })
    }

    pub(crate) fn is_list_stop(&self, stop_words: &[&str]) -> bool {
        match &self.peek().kind {
            TokenKind::Eof
            | TokenKind::RParen
            | TokenKind::DSemi
            | TokenKind::SemiAnd
            | TokenKind::DSemiAnd => true,
            TokenKind::Word(w) => stop_words.iter().any(|sw| sw == w),
            _ => false,
        }
    }

    pub(crate) fn parse_and_or(&mut self) -> Result<AndOrList, ParseError> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek().kind {
                TokenKind::AndIf => LogicOp::And,
                TokenKind::OrIf => LogicOp::Or,
                _ => break,
            };
            self.advance();
            self.skip_newlines();
            if self.is_eof() {
                return Err(ParseError::Incomplete(
                    "expected command after `&&` or `||`".into(),
                ));
            }
            let next_pipe = self.parse_pipeline()?;
            rest.push((op, next_pipe));
        }
        Ok(AndOrList { first, rest })
    }

    pub(crate) fn parse_pipeline(&mut self) -> Result<Pipeline, ParseError> {
        let mut negated = false;
        let mut timed = false;
        let mut saw_prefix = false;
        loop {
            if self.is_word("!") {
                self.advance();
                negated = !negated;
                saw_prefix = true;
            } else if self.is_word("time") {
                self.advance();
                timed = true;
                saw_prefix = true;
                if self.is_word("-p") {
                    self.advance();
                }
                if self.is_word("--") {
                    self.advance();
                }
            } else {
                break;
            }
        }

        let mut segments = Vec::new();
        if saw_prefix
            && (matches!(
                self.peek().kind,
                TokenKind::Eof
                    | TokenKind::Newline
                    | TokenKind::Semi
                    | TokenKind::Amp
                    | TokenKind::AndIf
                    | TokenKind::OrIf
                    | TokenKind::RParen
                    | TokenKind::DSemi
                    | TokenKind::SemiAnd
                    | TokenKind::DSemiAnd
            ) || (self.brace_depth > 0 && self.is_word("}")))
        {
            return Ok(Pipeline {
                negated,
                timed,
                segments,
            });
        }

        let first = self.parse_command()?;
        segments.push(PipeSegment {
            command: first,
            pipe_stderr: false,
        });

        while matches!(self.peek().kind, TokenKind::Pipe | TokenKind::PipeAnd) {
            let pipe_stderr = matches!(self.peek().kind, TokenKind::PipeAnd);
            if let Some(last) = segments.last_mut() {
                last.pipe_stderr = pipe_stderr;
            }
            self.advance();
            self.skip_newlines();
            if self.is_eof() {
                return Err(ParseError::Incomplete("expected command after `|`".into()));
            }
            let next_cmd = self.parse_command()?;
            segments.push(PipeSegment {
                command: next_cmd,
                pipe_stderr: false,
            });
        }

        Ok(Pipeline {
            negated,
            timed,
            segments,
        })
    }

    pub(crate) fn parse_command(&mut self) -> Result<Command, ParseError> {
        if let Some(cmd) = self.try_parse_compound_or_func()? {
            return Ok(cmd);
        }
        self.parse_simple_or_func()
    }
}
