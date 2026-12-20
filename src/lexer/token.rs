//! Immutable token definitions for the Bash-aligned lexer.

/// Source span within the lexed input string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
}

/// Redirection operator kinds (POSIX + Bash extensions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirOp {
    /// `<`
    Input,
    /// `>`
    Output,
    /// `>|`
    Clobber,
    /// `>>`
    Append,
    /// `<>`
    ReadWrite,
    /// `<&`
    DupIn,
    /// `>&`
    DupOut,
    /// `&>`
    BothOut,
    /// `&>>`
    BothAppend,
    /// `<<` or `<<-`
    HereDoc { strip_tabs: bool },
    /// `<<<`
    HereString,
}

/// Token variants produced by the lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Word(String),
    IoNumber(i32),
    IoVarName(String),
    Redir(RedirOp),
    HereDocBody { content: String, quoted: bool },
    ArithCmd(String),
    Pipe,
    PipeAnd,
    AndIf,
    OrIf,
    Amp,
    Semi,
    DSemi,
    SemiAnd,
    DSemiAnd,
    LParen,
    RParen,
    Newline,
    Eof,
}

/// A single lexed token with source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// Reason why input requires additional continuation lines (PS2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncompleteReason {
    SingleQuote,
    DoubleQuote,
    AnsiCQuote,
    Backtick,
    CommandSubst,
    ParamBrace,
    ArithExpr,
    ProcSubst,
    HereDoc(String),
    TrailingBackslash,
}

/// Lexer error outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexError {
    Incomplete(IncompleteReason),
    Syntax { message: String, line: usize },
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LexError::Incomplete(reason) => {
                write!(f, "unexpected EOF while looking for {reason:?}")
            }
            LexError::Syntax { message, line } => {
                write!(f, "syntax error near line {line}: {message}")
            }
        }
    }
}

impl TokenKind {
    pub fn as_word(&self) -> Option<&str> {
        match self {
            TokenKind::Word(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn is_command_separator(&self) -> bool {
        matches!(
            self,
            TokenKind::Pipe
                | TokenKind::PipeAnd
                | TokenKind::AndIf
                | TokenKind::OrIf
                | TokenKind::Amp
                | TokenKind::Semi
                | TokenKind::DSemi
                | TokenKind::SemiAnd
                | TokenKind::DSemiAnd
                | TokenKind::LParen
                | TokenKind::Newline
        )
    }
}
