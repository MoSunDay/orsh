//! Multi-line dynamic `.zsh-theme` parser supporting quoted multi-line strings,
//! backslash continuations, `+=` appends, theme-local variables, Zsh `%{$fg[...]%}`
//! colors, and zero-fork VCS/git helper substitutions (`$(git_prompt_info)`, `${vcs_info_msg_0_}`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::prompt::escape::{render_zsh_prompt, PromptContext};
use crate::prompt::git::VcsInfo;
use crate::prompt::themes::RenderedPrompt;

/// Loads and renders `<zsh_dir>/{custom/themes,themes}/<name>.zsh-theme` without spawning subshells.
pub fn try_load_zsh_theme(
    name: &str,
    ctx: &PromptContext,
    zsh_dir: Option<&Path>,
) -> Option<RenderedPrompt> {
    let base = zsh_dir?;
    let candidates = [
        base.join("custom/themes").join(format!("{name}.zsh-theme")),
        base.join("themes").join(format!("{name}.zsh-theme")),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let content = fs::read_to_string(path).ok()?;
    render_zsh_theme_source(&content, ctx)
}

/// Parses and renders raw `.zsh-theme` file text directly against `ctx`.
pub fn render_zsh_theme_source(content: &str, ctx: &PromptContext) -> Option<RenderedPrompt> {
    let vars = parse_theme_assignments(content);
    let prompt_tpl = vars.get("PROMPT").or_else(|| vars.get("PS1")).cloned()?;
    let rprompt_tpl = vars
        .get("RPROMPT")
        .or_else(|| vars.get("RPS1"))
        .cloned()
        .unwrap_or_default();

    let git_str = format_dynamic_git(ctx.vcs.as_ref(), &vars);
    let dirty_str = format_dirty_only(ctx.vcs.as_ref(), &vars);
    let left_raw = expand_theme_template(&prompt_tpl, &vars, &git_str, &dirty_str, ctx);
    let right_raw = expand_theme_template(&rprompt_tpl, &vars, &git_str, &dirty_str, ctx);

    Some(RenderedPrompt {
        left: render_zsh_prompt(&left_raw, ctx),
        right: render_zsh_prompt(&right_raw, ctx),
    })
}

/// Extracts top-level `KEY=VALUE` / `KEY+=VALUE` / `local|typeset ... KEY=VALUE` assignments,
/// handling multi-line single/double quotes, `\` continuations, and skipping function bodies.
pub fn parse_theme_assignments(src: &str) -> HashMap<String, String> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;

    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b';') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if brace_depth > 0 {
            i = skip_block_token(bytes, i, &mut brace_depth);
            continue;
        }

        // Skip function headers (`function foo {` or `foo() {`).
        if let Some(after_fn) = try_skip_func_header(src, i) {
            brace_depth += 1;
            i = after_fn;
            continue;
        }

        // Strip optional leading `local`, `typeset ...`, `export`, `setopt`, `if`/`fi`/`else`.
        let stmt_start = i;
        let mut cursor = i;
        if let Some(next) = strip_decl_prefix(src, cursor) {
            cursor = next;
        }

        if let Some((key, append, val_start)) = parse_assign_lhs(src, cursor) {
            let (raw_val, next_i) = read_theme_rhs(src, val_start);
            let expanded = expand_inline_vars(&raw_val, &vars);
            if append {
                vars.entry(key).or_default().push_str(&expanded);
            } else {
                vars.insert(key, expanded);
            }
            i = next_i;
            continue;
        }

        // Otherwise advance to end of current line (skipping quotes so `{` inside quotes won't confuse).
        i = advance_to_eol(bytes, stmt_start);
    }
    vars
}

fn skip_block_token(bytes: &[u8], mut i: usize, brace_depth: &mut usize) -> usize {
    match bytes[i] {
        b'{' => {
            *brace_depth += 1;
            i + 1
        }
        b'}' => {
            *brace_depth = brace_depth.saturating_sub(1);
            i + 1
        }
        b'\'' => {
            i += 1;
            while i < bytes.len() && bytes[i] != b'\'' {
                i += 1;
            }
            (i + 1).min(bytes.len())
        }
        b'"' => {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    2
                } else {
                    1
                };
            }
            (i + 1).min(bytes.len())
        }
        b'#' => {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            i
        }
        _ => i + 1,
    }
}

fn try_skip_func_header(src: &str, start: usize) -> Option<usize> {
    let rest = &src[start..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    let line = rest[..line_end].trim();
    if (line.starts_with("function ") || line.contains("()")) && line.ends_with('{') {
        let brace_rel = rest[..line_end].rfind('{')?;
        return Some(start + brace_rel + 1);
    }
    None
}

fn strip_decl_prefix(src: &str, start: usize) -> Option<usize> {
    let rest = &src[start..];
    for kw in ["local ", "typeset ", "export "] {
        if rest.starts_with(kw) {
            let mut p = start + kw.len();
            let bytes = src.as_bytes();
            loop {
                while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                    p += 1;
                }
                if p < bytes.len() && matches!(bytes[p], b'-' | b'+') {
                    while p < bytes.len() && !matches!(bytes[p], b' ' | b'\t' | b'\n') {
                        p += 1;
                    }
                } else {
                    break;
                }
            }
            return Some(p);
        }
    }
    None
}

fn parse_assign_lhs(src: &str, start: usize) -> Option<(String, bool, usize)> {
    let bytes = src.as_bytes();
    let mut i = start;
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return None;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let key = src[start..i].to_owned();
    if src[i..].starts_with("+=") {
        Some((key, true, i + 2))
    } else if bytes.get(i) == Some(&b'=') {
        Some((key, false, i + 1))
    } else {
        None
    }
}

fn read_theme_rhs(src: &str, start: usize) -> (String, usize) {
    let bytes = src.as_bytes();
    let mut i = start;
    let mut out = String::new();

    while i < bytes.len() {
        match bytes[i] {
            b'\n' | b';' => break,
            b' ' | b'\t' => break,
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => i += 2,
            b'\\' if i + 1 < bytes.len() => {
                let next = bytes[i + 1];
                if matches!(next, b'$' | b'"' | b'\\' | b'`') {
                    out.push(next as char);
                } else {
                    out.push('\\');
                    out.push(next as char);
                }
                i += 2;
            }
            b'\'' => {
                i += 1;
                let s = i;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                out.push_str(&src[s..i]);
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let next = bytes[i + 1];
                        if next == b'\n' {
                            i += 2;
                            continue;
                        }
                        if matches!(next, b'"' | b'\\' | b'$' | b'`') {
                            out.push(next as char);
                            i += 2;
                            continue;
                        }
                    }
                    let ch = src[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            _ => {
                let ch = src[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    (out, i)
}

fn advance_to_eol(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    (i + 1).min(bytes.len())
}

fn expand_inline_vars(raw: &str, vars: &HashMap<String, String>) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            if bytes.get(i + 1) == Some(&b'{') {
                if let Some(rel) = raw[i + 2..].find('}') {
                    let name = &raw[i + 2..i + 2 + rel];
                    if let Some(val) = vars.get(name) {
                        out.push_str(val);
                        i += rel + 3;
                        continue;
                    }
                }
            } else if bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            {
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                let name = &raw[i + 1..j];
                if let Some(val) = vars.get(name) {
                    out.push_str(val);
                    i = j;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn format_dynamic_git(vcs: Option<&VcsInfo>, vars: &HashMap<String, String>) -> String {
    let Some(v) = vcs else {
        return String::new();
    };
    let prefix = vars
        .get("ZSH_THEME_GIT_PROMPT_PREFIX")
        .map(String::as_str)
        .unwrap_or("(");
    let suffix = vars
        .get("ZSH_THEME_GIT_PROMPT_SUFFIX")
        .map(String::as_str)
        .unwrap_or(")");
    let dirty_s = vars
        .get("ZSH_THEME_GIT_PROMPT_DIRTY")
        .map(String::as_str)
        .unwrap_or("*");
    let clean_s = vars
        .get("ZSH_THEME_GIT_PROMPT_CLEAN")
        .map(String::as_str)
        .unwrap_or("");
    let status = if v.hide_dirty {
        ""
    } else if v.dirty {
        dirty_s
    } else {
        clean_s
    };
    format!("{prefix}{}{status}{suffix}", v.branch)
}

fn format_dirty_only(vcs: Option<&VcsInfo>, vars: &HashMap<String, String>) -> String {
    let Some(v) = vcs else {
        return String::new();
    };
    if v.hide_dirty {
        return String::new();
    }
    if v.dirty {
        vars.get("ZSH_THEME_GIT_PROMPT_DIRTY")
            .cloned()
            .unwrap_or_else(|| "*".to_owned())
    } else {
        vars.get("ZSH_THEME_GIT_PROMPT_CLEAN")
            .cloned()
            .unwrap_or_default()
    }
}

fn expand_theme_template(
    tpl: &str,
    vars: &HashMap<String, String>,
    git_str: &str,
    dirty_str: &str,
    ctx: &PromptContext,
) -> String {
    let pchar = if ctx.is_root { "#" } else { "$" };
    let mut s = expand_inline_vars(tpl, vars);
    for (pat, rep) in [
        ("$(git_prompt_info)", git_str),
        ("$(vcs_status)", git_str),
        ("$(mygit)", git_str),
        ("${git_info}", git_str),
        ("${vcs_info_msg_0_}", git_str),
        ("$(parse_git_dirty)", dirty_str),
        ("$(git_prompt_status)", dirty_str),
        ("$(prompt_char)", pchar),
        ("$(_user_host)", ""),
        ("$(ruby_prompt_info)", ""),
        ("$(rvm_prompt_info)", ""),
        ("$(nvm_prompt_info)", ""),
        ("$(virtualenv_prompt_info)", ""),
        ("$(vi_mode_prompt_info)", ""),
        ("$(_git_time_since_commit)", ""),
        ("$(git_prompt_short_sha)", ""),
        ("$(hg_prompt_info)", ""),
        ("$(svn_prompt_info)", ""),
        ("$(retcode)", ""),
        ("%{$(echotc UP 1)%}", ""),
        ("%{$(echotc DO 1)%}", ""),
    ] {
        if s.contains(pat) {
            s = s.replace(pat, rep);
        }
    }
    s
}
