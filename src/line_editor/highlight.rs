//! Zero-latency interactive syntax highlighter (command validity, strings, flags, operators, paths).

use std::path::Path;

use crate::builtins::is_builtin;
use crate::state::ShellState;
use crate::sys::is_executable_file;

const RESET: &str = "\x1b[0m";
const GREEN_CMD: &str = "\x1b[32m";
const RED_BAD_CMD: &str = "\x1b[31m";
const YELLOW_STR: &str = "\x1b[33m";
const CYAN_FLAG: &str = "\x1b[36m";
const MAGENTA_OP: &str = "\x1b[1;35m";
const GRAY_COMMENT: &str = "\x1b[90m";
const UNDERLINE: &str = "\x1b[4m";

/// Highlights a command line in a single fast pass without modifying visible character widths.
pub fn highlight_line(line: &str, state: &ShellState) -> String {
    if line.is_empty() {
        return String::new();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 48);
    let mut i = 0;
    let mut cmd_pos = true;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\n' {
            out.push(b as char);
            if b == b'\n' {
                cmd_pos = true;
            }
            i += 1;
            continue;
        }
        if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b';')) {
            out.push_str(GRAY_COMMENT);
            out.push_str(&line[i..]);
            out.push_str(RESET);
            break;
        }
        if matches!(b, b'|' | b'&' | b';' | b'(' | b')' | b'<' | b'>') {
            let start = i;
            i += 1;
            if i < bytes.len() && matches!(bytes[i], b'|' | b'&' | b'>' | b'<') {
                i += 1;
            }
            out.push_str(MAGENTA_OP);
            out.push_str(&line[start..i]);
            out.push_str(RESET);
            if matches!(b, b'|' | b'&' | b';' | b'(') {
                cmd_pos = true;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            let q = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && q == b'"' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(YELLOW_STR);
            out.push_str(&line[start..i]);
            out.push_str(RESET);
            cmd_pos = false;
            continue;
        }

        // Scan bare token
        let start = i;
        while i < bytes.len()
            && !matches!(
                bytes[i],
                b' ' | b'\t'
                    | b'\n'
                    | b'|'
                    | b'&'
                    | b';'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b'\''
                    | b'"'
            )
        {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
        let tok = &line[start..i];
        if cmd_pos {
            if is_env_assign_word(tok) {
                out.push_str(CYAN_FLAG);
                out.push_str(tok);
                out.push_str(RESET);
            } else if is_known_command(tok, state) {
                out.push_str(GREEN_CMD);
                out.push_str(tok);
                out.push_str(RESET);
                cmd_pos = matches!(
                    tok,
                    "if" | "then"
                        | "elif"
                        | "else"
                        | "do"
                        | "while"
                        | "until"
                        | "!"
                        | "{"
                        | "time"
                        | "sudo"
                        | "command"
                        | "builtin"
                );
            } else {
                out.push_str(RED_BAD_CMD);
                out.push_str(tok);
                out.push_str(RESET);
                cmd_pos = false;
            }
        } else if tok.starts_with('-') && tok.len() > 1 {
            out.push_str(CYAN_FLAG);
            out.push_str(tok);
            out.push_str(RESET);
        } else if looks_like_existing_path(tok, state) {
            out.push_str(UNDERLINE);
            out.push_str(tok);
            out.push_str(RESET);
        } else {
            out.push_str(tok);
        }
    }
    out
}

fn is_env_assign_word(w: &str) -> bool {
    let Some((lhs, _)) = w.split_once('=') else {
        return false;
    };
    !lhs.is_empty() && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_known_command(cmd: &str, state: &ShellState) -> bool {
    if is_builtin(cmd)
        || state.aliases.contains_key(cmd)
        || state.functions.contains_key(cmd)
        || state.cmd_hash.contains_key(cmd)
        || matches!(
            cmd,
            "if" | "then"
                | "elif"
                | "else"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "function"
                | "time"
                | "{"
                | "}"
                | "[["
                | "]]"
                | "!"
        )
    {
        return true;
    }
    if cmd.contains('/') {
        let p = Path::new(cmd);
        return is_executable_file(p) || (state.options.autocd && p.is_dir());
    }
    if state.options.autocd && Path::new(cmd).is_dir() {
        return true;
    }
    if let Some(path_env) = state.get_var_str("PATH") {
        for dir in path_env.split(':') {
            let full = Path::new(if dir.is_empty() { "." } else { dir }).join(cmd);
            if is_executable_file(&full) {
                return true;
            }
        }
    }
    false
}

fn looks_like_existing_path(tok: &str, state: &ShellState) -> bool {
    if tok.starts_with("~/") {
        if let Some(home) = state.get_var_str("HOME") {
            return Path::new(&format!("{home}{}", &tok[1..])).exists();
        }
    }
    (tok.contains('/') || tok.starts_with('.')) && Path::new(tok).exists()
}
