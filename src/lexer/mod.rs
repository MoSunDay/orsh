//! Bash-aligned lexer public API.

pub mod alias;
pub mod comsub;
pub mod heredoc;
pub mod scan;
pub mod subscan;
#[cfg(test)]
mod tests;
pub mod token;

use std::collections::HashMap;

pub use token::{IncompleteReason, LexError, RedirOp, Span, Token, TokenKind};

/// Tokenizes `input` without alias expansion (strict here-doc check for interactive REPL).
pub fn tokenize(input: &str) -> Result<Vec<Token>, LexError> {
    scan::scan_tokens(input)
}

/// Tokenizes `input` allowing EOF-terminated here-documents (non-interactive scripts & `$(...)`).
pub fn tokenize_eof(input: &str) -> Result<Vec<Token>, LexError> {
    scan::scan_tokens_with_eof(input, true)
}

/// Tokenizes `input` and expands command-position aliases (strict here-doc mode).
pub fn tokenize_with_aliases(
    input: &str,
    aliases: &HashMap<String, String>,
) -> Result<Vec<Token>, LexError> {
    let tokens = scan::scan_tokens(input)?;
    alias::expand_aliases(tokens, aliases)
}

/// Tokenizes `input` with alias expansion and EOF-terminated here-doc acceptance.
pub fn tokenize_with_aliases_eof(
    input: &str,
    aliases: &HashMap<String, String>,
) -> Result<Vec<Token>, LexError> {
    let tokens = scan::scan_tokens_with_eof(input, true)?;
    alias::expand_aliases(tokens, aliases)
}
