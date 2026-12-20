//! Command-position alias expansion with recursion guard and trailing-space chaining.

use std::collections::{HashMap, HashSet};

use crate::lexer::scan::scan_tokens;
use crate::lexer::token::{LexError, Token, TokenKind};

const MAX_ALIAS_DEPTH: usize = 32;

/// Expands command-position aliases on a token stream cleanly without mutating the input map.
pub fn expand_aliases(
    tokens: Vec<Token>,
    aliases: &HashMap<String, String>,
) -> Result<Vec<Token>, LexError> {
    if aliases.is_empty() {
        return Ok(tokens);
    }
    let mut active = HashSet::new();
    expand_inner(tokens, aliases, &mut active, 0)
}

fn expand_inner(
    tokens: Vec<Token>,
    aliases: &HashMap<String, String>,
    active: &mut HashSet<String>,
    depth: usize,
) -> Result<Vec<Token>, LexError> {
    if depth >= MAX_ALIAS_DEPTH {
        return Ok(tokens);
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut cmd_pos = true;
    let mut skip_next_word = false;

    for tok in tokens {
        if skip_next_word {
            skip_next_word = false;
            out.push(tok);
            continue;
        }
        match &tok.kind {
            TokenKind::Eof => {
                out.push(tok);
                break;
            }
            k if k.is_command_separator() => {
                cmd_pos = true;
                out.push(tok);
            }
            TokenKind::Redir(_) => {
                skip_next_word = true;
                out.push(tok);
            }
            TokenKind::IoNumber(_) | TokenKind::IoVarName(_) | TokenKind::HereDocBody { .. } => {
                out.push(tok);
            }
            TokenKind::Word(w) if cmd_pos => {
                if is_assignment_prefix(w) {
                    // Assignments precede the command word; command position remains true!
                    out.push(tok);
                    continue;
                }
                if is_prefix_keyword(w) {
                    out.push(tok);
                    continue;
                }
                if let Some(replacement) = aliases.get(w) {
                    if !active.contains(w) {
                        let chains_next = replacement.ends_with(' ') || replacement.ends_with('\t');
                        active.insert(w.clone());
                        let mut sub_tokens = scan_tokens(replacement)?;
                        if matches!(sub_tokens.last().map(|t| &t.kind), Some(TokenKind::Eof)) {
                            sub_tokens.pop();
                        }
                        let expanded = expand_inner(sub_tokens, aliases, active, depth + 1)?;
                        active.remove(w);
                        out.extend(expanded);
                        cmd_pos = chains_next;
                        continue;
                    }
                }
                cmd_pos = false;
                out.push(tok);
            }
            _ => {
                cmd_pos = false;
                out.push(tok);
            }
        }
    }
    Ok(out)
}

fn is_prefix_keyword(w: &str) -> bool {
    matches!(
        w,
        "if" | "then" | "elif" | "else" | "do" | "while" | "until" | "!" | "{" | "time"
    )
}

fn is_assignment_prefix(w: &str) -> bool {
    let Some(eq) = w.find('=') else {
        return false;
    };
    let lhs = &w[..eq];
    let lhs = lhs.strip_suffix('+').unwrap_or(lhs);
    let mut chars = lhs.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
