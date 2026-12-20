//! Single-pass Bash-compatible lexical scanner.

use crate::lexer::heredoc::{consume_pending_heredocs, parse_heredoc_delimiter, PendingHereDoc};
use crate::lexer::subscan::{
    scan_backtick, scan_balanced_parens, scan_dollar_expr, scan_double_quoted, try_scan_arith_cmd,
};
use crate::lexer::token::{IncompleteReason, LexError, RedirOp, Span, Token, TokenKind};

struct Scanner<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    tokens: Vec<Token>,
    pending_heredocs: Vec<PendingHereDoc>,
    expect_heredoc_delim: Option<bool>,
    allow_eof_heredoc: bool,
}

/// Scans `src` into a token sequence terminated by `TokenKind::Eof`.
pub fn scan_tokens(src: &str) -> Result<Vec<Token>, LexError> {
    scan_tokens_with_eof(src, false)
}

/// Scans `src`, optionally allowing EOF-terminated here-documents (non-interactive scripts).
pub fn scan_tokens_with_eof(src: &str, allow_eof_heredoc: bool) -> Result<Vec<Token>, LexError> {
    let mut sc = Scanner {
        src,
        bytes: src.as_bytes(),
        pos: 0,
        line: 1,
        tokens: Vec::with_capacity(src.len() / 6 + 4),
        pending_heredocs: Vec::new(),
        expect_heredoc_delim: None,
        allow_eof_heredoc,
    };
    sc.run()?;
    Ok(sc.tokens)
}

impl<'a> Scanner<'a> {
    fn run(&mut self) -> Result<(), LexError> {
        while self.pos < self.bytes.len() {
            self.skip_spaces_and_line_cont();
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            if b == b'#' {
                self.skip_comment();
                continue;
            }
            if b == b'\n' {
                let start = self.pos;
                let line = self.line;
                self.pos += 1;
                self.line += 1;
                self.push_tok(TokenKind::Newline, start, line);
                if !self.pending_heredocs.is_empty() {
                    consume_pending_heredocs(
                        self.src,
                        &mut self.pos,
                        &mut self.line,
                        &mut self.pending_heredocs,
                        &mut self.tokens,
                        self.allow_eof_heredoc,
                    )?;
                }
                continue;
            }
            if b == b'\r' {
                self.pos += 1;
                continue;
            }
            if self.try_scan_operator()? {
                continue;
            }
            self.scan_word()?;
        }
        if !self.pending_heredocs.is_empty() {
            if !self.allow_eof_heredoc {
                let delim = self.pending_heredocs[0].delimiter.clone();
                return Err(LexError::Incomplete(IncompleteReason::HereDoc(delim)));
            }
            consume_pending_heredocs(
                self.src,
                &mut self.pos,
                &mut self.line,
                &mut self.pending_heredocs,
                &mut self.tokens,
                true,
            )?;
        }
        self.push_tok(TokenKind::Eof, self.pos, self.line);
        Ok(())
    }

    fn push_tok(&mut self, kind: TokenKind, start: usize, line: usize) {
        self.tokens.push(Token {
            kind,
            span: Span {
                start,
                end: self.pos,
                line,
            },
        });
    }

    fn skip_spaces_and_line_cont(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' => self.pos += 1,
                b'\\' if self.peek_at(1) == Some(b'\n') => {
                    self.pos += 2;
                    self.line += 1;
                }
                b'\\' if self.peek_at(1) == Some(b'\r') && self.peek_at(2) == Some(b'\n') => {
                    self.pos += 3;
                    self.line += 1;
                }
                _ => break,
            }
        }
    }

    fn skip_comment(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
            self.pos += 1;
        }
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn try_scan_operator(&mut self) -> Result<bool, LexError> {
        let start = self.pos;
        let line = self.line;
        let b = self.bytes[self.pos];
        let b1 = self.peek_at(1);
        let b2 = self.peek_at(2);

        if (b == b'<' || b == b'>') && b1 == Some(b'(') {
            return Ok(false);
        }

        if b == b'(' && b1 == Some(b'(') && self.can_start_arith_cmd() {
            if let Some((inner, end_pos, end_line)) =
                try_scan_arith_cmd(self.src, self.pos, self.line)?
            {
                self.pos = end_pos;
                self.line = end_line;
                self.push_tok(TokenKind::ArithCmd(inner), start, line);
                return Ok(true);
            }
        }

        let (kind, len) = match (b, b1, b2) {
            (b'<', Some(b'<'), Some(b'<')) => (TokenKind::Redir(RedirOp::HereString), 3),
            (b'<', Some(b'<'), Some(b'-')) => {
                (TokenKind::Redir(RedirOp::HereDoc { strip_tabs: true }), 3)
            }
            (b'<', Some(b'<'), _) => (TokenKind::Redir(RedirOp::HereDoc { strip_tabs: false }), 2),
            (b'&', Some(b'>'), Some(b'>')) => (TokenKind::Redir(RedirOp::BothAppend), 3),
            (b'&', Some(b'>'), _) => (TokenKind::Redir(RedirOp::BothOut), 2),
            (b';', Some(b';'), Some(b'&')) => (TokenKind::DSemiAnd, 3),
            (b';', Some(b';'), _) => (TokenKind::DSemi, 2),
            (b';', Some(b'&'), _) => (TokenKind::SemiAnd, 2),
            (b'|', Some(b'|'), _) => (TokenKind::OrIf, 2),
            (b'|', Some(b'&'), _) => (TokenKind::PipeAnd, 2),
            (b'&', Some(b'&'), _) => (TokenKind::AndIf, 2),
            (b'>', Some(b'>'), _) => (TokenKind::Redir(RedirOp::Append), 2),
            (b'>', Some(b'|'), _) => (TokenKind::Redir(RedirOp::Clobber), 2),
            (b'>', Some(b'&'), _) => (TokenKind::Redir(RedirOp::DupOut), 2),
            (b'<', Some(b'&'), _) => (TokenKind::Redir(RedirOp::DupIn), 2),
            (b'<', Some(b'>'), _) => (TokenKind::Redir(RedirOp::ReadWrite), 2),
            (b'|', _, _) => (TokenKind::Pipe, 1),
            (b'&', _, _) => (TokenKind::Amp, 1),
            (b';', _, _) => (TokenKind::Semi, 1),
            (b'(', _, _) => (TokenKind::LParen, 1),
            (b')', _, _) => (TokenKind::RParen, 1),
            (b'<', _, _) => (TokenKind::Redir(RedirOp::Input), 1),
            (b'>', _, _) => (TokenKind::Redir(RedirOp::Output), 1),
            _ => return Ok(false),
        };

        if let TokenKind::Redir(RedirOp::HereDoc { strip_tabs }) = kind {
            self.expect_heredoc_delim = Some(strip_tabs);
        }
        self.pos += len;
        self.push_tok(kind, start, line);
        Ok(true)
    }

    fn can_start_arith_cmd(&self) -> bool {
        match self.tokens.last().map(|t| &t.kind) {
            None => true,
            Some(k) if k.is_command_separator() => true,
            Some(TokenKind::Word(w)) => matches!(
                w.as_str(),
                "if" | "elif" | "then" | "else" | "while" | "until" | "do" | "for" | "!" | "{"
            ),
            _ => false,
        }
    }

    fn scan_word(&mut self) -> Result<(), LexError> {
        let start = self.pos;
        let line = self.line;
        let mut word = String::new();

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b' ' | b'\t' | b'\n' | b'\r' | b'|' | b'&' | b';' | b')' => break,
                b'(' => {
                    // Extglob `@(...)`, `!(...)`, `?(...)`, `*(...)`, `+(...)` stays inside word.
                    if matches!(
                        word.as_bytes().last(),
                        Some(b'@' | b'!' | b'?' | b'*' | b'+')
                    ) && !word.ends_with('=')
                    {
                        let sub_start = self.pos;
                        let (np, nln) =
                            scan_balanced_parens(self.bytes, self.pos, self.line, false)?;
                        word.push_str(&self.src[sub_start..np]);
                        self.pos = np;
                        self.line = nln;
                        continue;
                    }
                    break;
                }
                b'<' | b'>' => {
                    if self.peek_at(1) == Some(b'(') {
                        let sub_start = self.pos;
                        let (np, nln) =
                            scan_balanced_parens(self.bytes, self.pos + 1, self.line, true)?;
                        word.push_str(&self.src[sub_start..np]);
                        self.pos = np;
                        self.line = nln;
                        continue;
                    }
                    break;
                }
                b'\\' => {
                    if self.pos + 1 >= self.bytes.len() {
                        return Err(LexError::Incomplete(IncompleteReason::TrailingBackslash));
                    }
                    if self.bytes[self.pos + 1] == b'\n' {
                        self.pos += 2;
                        self.line += 1;
                        continue;
                    }
                    let ch = self.src[self.pos + 1..].chars().next().unwrap();
                    word.push('\\');
                    word.push(ch);
                    self.pos += 1 + ch.len_utf8();
                }
                b'\'' => {
                    let q_start = self.pos;
                    self.pos += 1;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\'' {
                        if self.bytes[self.pos] == b'\n' {
                            self.line += 1;
                        }
                        self.pos += 1;
                    }
                    if self.pos >= self.bytes.len() {
                        return Err(LexError::Incomplete(IncompleteReason::SingleQuote));
                    }
                    self.pos += 1;
                    word.push_str(&self.src[q_start..self.pos]);
                }
                b'"' => {
                    let q_start = self.pos;
                    let (np, nln) = scan_double_quoted(self.bytes, self.pos, self.line)?;
                    word.push_str(&self.src[q_start..np]);
                    self.pos = np;
                    self.line = nln;
                }
                b'`' => {
                    let bt_start = self.pos;
                    let (np, nln) = scan_backtick(self.bytes, self.pos, self.line)?;
                    word.push_str(&self.src[bt_start..np]);
                    self.pos = np;
                    self.line = nln;
                }
                b'$' => {
                    let d_start = self.pos;
                    let (np, nln) = scan_dollar_expr(self.bytes, self.pos, self.line, false)?;
                    word.push_str(&self.src[d_start..np]);
                    self.pos = np;
                    self.line = nln;
                }
                _ => {
                    let ch = self.src[self.pos..].chars().next().unwrap();
                    word.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }

        self.emit_word_token(word, start, line);
        Ok(())
    }

    fn emit_word_token(&mut self, word: String, start: usize, line: usize) {
        let span = Span {
            start,
            end: self.pos,
            line,
        };
        let next_is_redir = matches!(self.bytes.get(self.pos), Some(b'<') | Some(b'>'))
            && self.bytes.get(self.pos + 1) != Some(&b'(');
        if next_is_redir && self.expect_heredoc_delim.is_none() {
            if !word.is_empty() && word.bytes().all(|c| c.is_ascii_digit()) {
                if let Ok(fd) = word.parse::<i32>() {
                    self.tokens.push(Token {
                        kind: TokenKind::IoNumber(fd),
                        span,
                    });
                    return;
                }
            }
            if word.starts_with('{') && word.ends_with('}') && word.len() > 2 {
                let inner = &word[1..word.len() - 1];
                if is_valid_var_fd_name(inner) {
                    self.tokens.push(Token {
                        kind: TokenKind::IoVarName(inner.to_owned()),
                        span,
                    });
                    return;
                }
            }
        }

        if let Some(strip_tabs) = self.expect_heredoc_delim.take() {
            let (delimiter, quoted) = parse_heredoc_delimiter(&word);
            self.tokens.push(Token {
                kind: TokenKind::Word(word),
                span,
            });
            let body_idx = self.tokens.len();
            self.tokens.push(Token {
                kind: TokenKind::HereDocBody {
                    content: String::new(),
                    quoted,
                },
                span,
            });
            self.pending_heredocs.push(PendingHereDoc {
                token_index: body_idx,
                delimiter,
                strip_tabs,
                quoted,
            });
            return;
        }

        self.tokens.push(Token {
            kind: TokenKind::Word(word),
            span,
        });
    }
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_var_fd_name(s: &str) -> bool {
    if is_valid_ident(s) {
        return true;
    }
    if let Some((base, rest)) = s.split_once('[') {
        return is_valid_ident(base) && rest.ends_with(']') && rest.len() > 1;
    }
    false
}
