//! Bash 7-stage word expansion pipeline:
//! 1. Brace expansion  2. Tilde expansion  3. Param/Cmd/Arith/Proc substitution
//! 4. IFS word splitting  5. Pathname globbing  6. Quote removal.

pub mod brace;
pub mod glob;
pub mod glob_ops;
pub mod param;
pub mod param_ops;
pub mod pathname;
pub mod split;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
pub mod tilde;
pub mod word;

use crate::expand::brace::expand_braces;
use crate::expand::pathname::{escape_glob_chars, expand_pathname};
use crate::expand::split::{decode_ansi_c, split_and_prepare_glob, Piece};
pub use crate::expand::tilde::expand_tilde;
use crate::expand::word::{
    expand_dollar, expand_double_quoted, expand_word_to_pieces, unescape_backtick,
};
use crate::lexer::subscan::scan_backtick;
use crate::state::ShellState;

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
    let tilde_word = expand_tilde(word, state, false);
    let pieces = expand_word_to_pieces(&tilde_word, state, cb)?;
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

/// Expands the replacement string of `${var/pat/rep}`, escaping quoted `&`/`\` when `patsub_replacement` is on.
pub(crate) fn expand_patsub_rep_word(
    word: &str,
    patsub_repl: bool,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<String, String> {
    if !patsub_repl {
        return expand_word_nosplit(word, state, cb);
    }
    let pieces = expand_word_to_pieces(word, state, cb)?;
    let mut out = String::new();
    for p in pieces {
        if let Piece::Text { text, quoted } = p {
            if quoted {
                for ch in text.chars() {
                    if ch == '&' || ch == '\\' {
                        out.push('\\');
                    }
                    out.push(ch);
                }
            } else {
                out.push_str(&text);
            }
        }
    }
    Ok(out)
}

/// Expands the argument word of `${var:-word}` / `${var:+word}` respecting whether the enclosing
/// parameter expansion is inside double quotes (`in_dq`).
pub(crate) fn expand_param_word_pieces(
    word: &str,
    in_dq: bool,
    is_assign_op: bool,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<Vec<Piece>, String> {
    if !in_dq {
        let tilde_word = expand_tilde(word, state, is_assign_op);
        return expand_word_to_pieces(&tilde_word, state, cb);
    }
    let bytes = word.as_bytes();
    let mut i = 0;
    let mut pieces = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                let next = bytes[i + 1];
                if next == b'\n' {
                    i += 2;
                } else if matches!(next, b'"' | b'\\' | b'$' | b'`' | b'}') {
                    pieces.push(Piece::Text {
                        text: (next as char).to_string(),
                        quoted: true,
                    });
                    i += 2;
                } else {
                    pieces.push(Piece::Text {
                        text: "\\".to_owned(),
                        quoted: true,
                    });
                    i += 1;
                }
            }
            b'"' => {
                i = expand_double_quoted(word, i, state, cb, &mut pieces)?;
            }
            b'`' => {
                let end = scan_backtick(bytes, i, 1)
                    .map(|(e, _)| e)
                    .map_err(|e| e.to_string())?;
                let inner = unescape_backtick(&word[i + 1..end - 1]);
                let out = (cb.cmd_subst)(state, &inner)?;
                pieces.push(Piece::Text {
                    text: out,
                    quoted: true,
                });
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'')
                && state.options.extquote
                && !state.in_heredoc_expand =>
            {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j] != b'\'' {
                    j += if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        2
                    } else {
                        1
                    };
                }
                pieces.push(Piece::Text {
                    text: decode_ansi_c(&word[i + 2..j]),
                    quoted: true,
                });
                i = (j + 1).min(bytes.len());
            }
            b'$' => {
                i = expand_dollar(word, i, true, state, cb, &mut pieces)?;
            }
            _ => {
                let seg_start = i;
                while i < bytes.len() && !matches!(bytes[i], b'"' | b'\\' | b'$' | b'`') {
                    let ch = word[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
                pieces.push(Piece::Text {
                    text: word[seg_start..i].to_owned(),
                    quoted: true,
                });
            }
        }
    }
    Ok(pieces)
}

pub(crate) fn pieces_to_string(pieces: &[Piece]) -> String {
    let mut s = String::new();
    for p in pieces {
        if let Piece::Text { text, .. } = p {
            s.push_str(text);
        }
    }
    s
}

/// Expands an unquoted here-document body (expands `$`, `` ` ``, `\$`/`\\`/`\``/`\nl`, keeps quotes literal).
pub fn expand_heredoc_body(
    body: &str,
    state: &mut ShellState,
    cb: &mut ExpandCallbacks<'_>,
) -> Result<String, String> {
    let prev_hd = state.in_heredoc_expand;
    state.in_heredoc_expand = true;
    let res = expand_heredoc_inner(body, state, cb);
    state.in_heredoc_expand = prev_hd;
    res
}

fn expand_heredoc_inner(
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
