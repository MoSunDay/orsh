//! Bash 7-stage word expansion pipeline:
//! 1. Brace expansion  2. Tilde expansion  3. Param/Cmd/Arith/Proc substitution
//! 4. IFS word splitting  5. Pathname globbing  6. Quote removal.

pub mod brace;
pub mod glob;
pub mod param;
pub mod param_ops;
pub mod pathname;
pub mod split;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
pub mod word;

use crate::expand::brace::expand_braces;
use crate::expand::pathname::{escape_glob_chars, expand_pathname};
use crate::expand::split::{split_and_prepare_glob, Piece};
use crate::expand::word::{expand_dollar, expand_word_to_pieces, unescape_backtick};
use crate::lexer::subscan::scan_backtick;
use crate::state::ShellState;
use crate::sys;

/// Dependency-injected callbacks for command substitution `$(...)` and process substitution `<(...)`.
pub struct ExpandCallbacks<'a> {
    pub cmd_subst: &'a mut dyn FnMut(&mut ShellState, &str) -> Result<String, String>,
    pub proc_subst: &'a mut dyn FnMut(&mut ShellState, &str, bool) -> Result<String, String>,
}

/// Default no-op callbacks used in isolated unit tests when execution engine is absent.
pub fn noop_cmd_subst(_state: &mut ShellState, _cmd: &str) -> Result<String, String> {
    Ok(String::new())
}

pub fn noop_proc_subst(
    _state: &mut ShellState,
    _cmd: &str,
    _is_input: bool,
) -> Result<String, String> {
    Ok("/dev/null".to_owned())
}

/// Full 7-stage Bash expansion for command arguments or `for` word lists.
pub fn expand_words(
    words: &[String],
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<Vec<String>, String> {
    let ifs = state.ifs();
    let mut final_words = Vec::with_capacity(words.len());

    for raw in words {
        let braced = expand_braces(raw);
        for bw in braced {
            let tilde_word = expand_tilde(&bw, state, false);
            let pieces = expand_word_to_pieces(&tilde_word, state, cb)?;
            let split_words = split_and_prepare_glob(&pieces, &ifs);
            for sw in split_words {
                let globbed = expand_pathname(&sw, &state.options)?;
                final_words.extend(globbed);
            }
        }
    }
    Ok(final_words)
}

/// Expands a single word WITHOUT brace expansion, IFS splitting, or pathname globbing.
pub fn expand_word_nosplit(
    word: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<String, String> {
    let tilde_word = expand_tilde(word, state, true);
    let pieces = expand_word_to_pieces(&tilde_word, state, cb)?;
    let mut out = String::new();
    let ifs_first = state.ifs().chars().next();
    for p in pieces {
        match p {
            Piece::Text { text, .. } => out.push_str(&text),
            Piece::Boundary => {
                if let Some(c) = ifs_first {
                    out.push(c);
                }
            }
        }
    }
    Ok(out)
}

/// Expands a pattern word (`case` patterns, `[[ == ]]`, `${var#pat}`):
/// quoted glob metacharacters become escaped while unquoted globs stay active.
pub fn expand_pattern_word(
    word: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<String, String> {
    let pieces = expand_word_to_pieces(word, state, cb)?;
    let mut out = String::new();
    for p in pieces {
        if let Piece::Text { text, quoted } = p {
            if quoted {
                out.push_str(&escape_glob_chars(&text));
            } else {
                out.push_str(&text);
            }
        }
    }
    Ok(out)
}

/// Expands an unquoted here-document body (expands `$`, `` ` ``, `\$`/`\\`/`\``/`\nl`, keeps quotes literal).
pub fn expand_heredoc_body(
    body: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<String, String> {
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut out = String::with_capacity(body.len());
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                let next = bytes[i + 1];
                if next == b'\n' {
                    i += 2;
                } else if matches!(next, b'$' | b'`' | b'\\') {
                    out.push(next as char);
                    i += 2;
                } else {
                    out.push('\\');
                    i += 1;
                }
            }
            b'$' => {
                let mut tmp = Vec::new();
                i = expand_dollar(body, i, true, state, cb, &mut tmp)?;
                for p in tmp {
                    if let Piece::Text { text, .. } = p {
                        out.push_str(&text);
                    }
                }
            }
            b'`' => {
                let end = scan_backtick(bytes, i, 1)
                    .map(|(e, _)| e)
                    .map_err(|e| e.to_string())?;
                let inner = unescape_backtick(&body[i + 1..end - 1]);
                out.push_str(&(cb.cmd_subst)(state, &inner)?);
                i = end;
            }
            _ => {
                let ch = body[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    Ok(out)
}

/// Stage 2: Tilde expansion (`~`, `~+`, `~-`, `~user`).
pub fn expand_tilde(word: &str, state: &ShellState, is_assignment: bool) -> String {
    if !word.starts_with('~') && !(is_assignment && word.contains(":~")) {
        return word.to_owned();
    }
    if is_assignment && word.contains(':') {
        return word
            .split(':')
            .map(|seg| expand_single_tilde(seg, state))
            .collect::<Vec<_>>()
            .join(":");
    }
    expand_single_tilde(word, state)
}

fn expand_single_tilde(word: &str, state: &ShellState) -> String {
    let Some(rest) = word.strip_prefix('~') else {
        return word.to_owned();
    };
    let slash_pos = rest.find('/').unwrap_or(rest.len());
    let prefix = &rest[..slash_pos];
    let suffix = &rest[slash_pos..];
    if prefix.contains('\'') || prefix.contains('"') || prefix.contains('\\') {
        return word.to_owned();
    }
    let replacement = match prefix {
        "" => state.get_var_str("HOME"),
        "+" => state.get_var_str("PWD"),
        "-" => state.get_var_str("OLDPWD"),
        user => sys::user_home_dir(user),
    };
    match replacement {
        Some(dir) => format!("'{dir}'{suffix}"),
        None => word.to_owned(),
    }
}
