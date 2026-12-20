//! Native zero-fork `fzf` engine + optional external `fzf` fallback (`Ctrl+R`, `Ctrl+T`,
//! `Alt+C`, `**` triggers).
//!
//! Uses a built-in pure-Rust inline fuzzy TUI by default (`ORSH_FZF_MODE=auto|native`),
//! automatically delegating to external `$HOME/.fzf/bin/fzf` when `ORSH_FZF_MODE=external`
//! or when `FZF_*_OPTS` requests external-only flags (`--preview`, `--bind`, `--tmux`).

pub mod fuzzy;
pub mod native_ui;
pub mod trigger;
pub mod widgets;

#[cfg(test)]
mod tests;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::fzf::native_ui::{run_native_fzf, NativeFzfConfig};
use crate::state::ShellState;

/// Execution backend selected for interactive fuzzy selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FzfMode {
    Native,
    External,
}

/// Resolves whether to run the built-in pure-Rust zero-fork TUI or external `fzf`.
///
/// Controlled by `$ORSH_FZF_MODE` (`native`, `external`, or default `auto`).
/// In `auto` mode, external `fzf` is only used when `FZF_DEFAULT_OPTS` or the active
/// widget's `FZF_*_OPTS` uses external-only flags (`--preview`, `--bind`, `--tmux`,
/// `--with-nth`) and an external `fzf` binary is available.
pub fn resolve_fzf_mode(state: &ShellState, widget_opts_var: Option<&str>) -> FzfMode {
    if let Some(mode) = state.get_var_str("ORSH_FZF_MODE") {
        match mode.trim().to_ascii_lowercase().as_str() {
            "native" | "builtin" => return FzfMode::Native,
            "external" | "bin" => return FzfMode::External,
            _ => {}
        }
    }
    if has_external_only_opts(state, widget_opts_var) && find_fzf_binary(state).is_some() {
        FzfMode::External
    } else {
        FzfMode::Native
    }
}

fn has_external_only_opts(state: &ShellState, widget_opts_var: Option<&str>) -> bool {
    let mut all_opts = Vec::new();
    if let Some(def) = state.get_var_str("FZF_DEFAULT_OPTS") {
        all_opts.extend(split_shell_opts(&def));
    }
    if let Some(var) = widget_opts_var {
        if let Some(val) = state.get_var_str(var) {
            all_opts.extend(split_shell_opts(&val));
        }
    }
    all_opts.iter().any(|tok| {
        tok == "--preview"
            || tok.starts_with("--preview=")
            || tok == "--preview-window"
            || tok.starts_with("--preview-window=")
            || tok == "--bind"
            || tok.starts_with("--bind=")
            || tok == "--tmux"
            || tok.starts_with("--tmux=")
            || tok == "--with-nth"
            || tok.starts_with("--with-nth=")
    })
}

/// Unified picker entrypoint dispatching to pure-Rust zero-fork `native_ui` or external `fzf`.
pub fn run_fzf_picker(
    state: &ShellState,
    candidates: &[String],
    cfg: &NativeFzfConfig,
    widget_opts_var: Option<&str>,
    extra_external_args: &[String],
    null_delimited_out: bool,
) -> FzfResult {
    if candidates.is_empty() {
        return FzfResult::Cancelled;
    }
    if resolve_fzf_mode(state, widget_opts_var) == FzfMode::Native {
        return run_native_fzf(candidates, cfg);
    }
    let payload: Vec<u8> = if null_delimited_out {
        let cap: usize = candidates.iter().map(|s| s.len() + 1).sum();
        let mut buf = Vec::with_capacity(cap);
        for item in candidates {
            buf.extend_from_slice(item.as_bytes());
            buf.push(0);
        }
        buf
    } else {
        candidates.join("\n").into_bytes()
    };
    match run_fzf_stdin(
        state,
        &payload,
        widget_opts_var,
        extra_external_args,
        null_delimited_out,
    ) {
        FzfResult::Unavailable => run_native_fzf(candidates, cfg),
        other => other,
    }
}

/// Result of running `fzf` over a candidate stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FzfResult {
    Selected(Vec<String>),
    Cancelled,
    Unavailable,
}

/// Discovers the `fzf` executable, preferring `$HOME/.fzf/bin/fzf` over `$PATH`.
pub fn find_fzf_binary(state: &ShellState) -> Option<PathBuf> {
    if let Some(custom) = state.get_var_str("ORSH_FZF_BIN").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(custom);
        return is_executable(&p).then_some(p);
    }
    let home = state
        .get_var_str("HOME")
        .or_else(|| std::env::var("HOME").ok());
    if let Some(h) = home {
        let preferred = PathBuf::from(h).join(".fzf/bin/fzf");
        if is_executable(&preferred) {
            return Some(preferred);
        }
    }
    let path_var = state
        .get_var_str("PATH")
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    for dir in path_var.split(':').filter(|d| !d.is_empty()) {
        let cand = Path::new(dir).join("fzf");
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

fn is_executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
}

/// Resolves the command binary and leading wrapper args (`fzf` or `fzf-tmux` inside `$TMUX`).
pub fn resolve_fzf_command(state: &ShellState) -> Option<(PathBuf, Vec<String>)> {
    let fzf_bin = find_fzf_binary(state)?;
    let in_tmux = state.get_var_str("TMUX").is_some_and(|v| !v.is_empty());
    let want_tmux = state.get_var_str("FZF_TMUX").as_deref() == Some("1")
        || state
            .get_var_str("FZF_TMUX_OPTS")
            .is_some_and(|v| !v.trim().is_empty());

    if in_tmux && want_tmux {
        if let Some(parent) = fzf_bin.parent() {
            let tmux_bin = parent.join("fzf-tmux");
            if is_executable(&tmux_bin) {
                let mut prefix = Vec::new();
                if let Some(opts) = state.get_var_str("FZF_TMUX_OPTS") {
                    prefix.extend(split_shell_opts(&opts));
                } else {
                    let h = state
                        .get_var_str("FZF_TMUX_HEIGHT")
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "40%".to_owned());
                    prefix.push(format!("-d{h}"));
                }
                prefix.push("--".to_owned());
                return Some((tmux_bin, prefix));
            }
        }
    }
    Some((fzf_bin, Vec::new()))
}

/// Quote-aware shell option splitter for `FZF_DEFAULT_OPTS` and `FZF_*_OPTS`.
pub fn split_shell_opts(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut has_tok = false;

    for ch in raw.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            has_tok = true;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                has_tok = true;
            }
            '\'' => {
                in_single = true;
                has_tok = true;
            }
            '"' => {
                in_double = true;
                has_tok = true;
            }
            c if c.is_ascii_whitespace() => {
                if has_tok {
                    out.push(std::mem::take(&mut cur));
                    has_tok = false;
                }
            }
            c => {
                cur.push(c);
                has_tok = true;
            }
        }
    }
    if has_tok {
        out.push(cur);
    }
    out
}

/// Assembles `FZF_DEFAULT_OPTS` + widget env var options + explicit widget args.
pub fn build_fzf_args(
    state: &ShellState,
    widget_opts_var: Option<&str>,
    extra_args: &[String],
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(def) = state.get_var_str("FZF_DEFAULT_OPTS") {
        args.extend(split_shell_opts(&def));
    }
    if let Some(var) = widget_opts_var {
        if let Some(val) = state.get_var_str(var) {
            args.extend(split_shell_opts(&val));
        }
    }
    args.extend(extra_args.iter().cloned());
    args
}

/// Safely quotes a selected path or argument for insertion into the shell buffer.
pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_owned();
    }
    let safe = s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b'.' | b'_' | b'-' | b'+' | b':' | b'@' | b'%' | b',' | b'='
            )
    });
    if safe {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Spawns `fzf`, streams `input` to its stdin, inherits TTY stderr, and parses stdout selections.
pub fn run_fzf_stdin(
    state: &ShellState,
    input: &[u8],
    widget_opts_var: Option<&str>,
    extra_args: &[String],
    null_delimited_out: bool,
) -> FzfResult {
    let Some((bin, mut cmd_args)) = resolve_fzf_command(state) else {
        return FzfResult::Unavailable;
    };
    cmd_args.extend(build_fzf_args(state, widget_opts_var, extra_args));

    let Ok(mut child) = Command::new(&bin)
        .args(&cmd_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    else {
        return FzfResult::Unavailable;
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let Ok(output) = child.wait_with_output() else {
        return FzfResult::Cancelled;
    };
    if !output.status.success() {
        return FzfResult::Cancelled;
    }

    let items: Vec<String> = if null_delimited_out {
        output
            .stdout
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect()
    } else {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };

    if items.is_empty() {
        FzfResult::Cancelled
    } else {
        FzfResult::Selected(items)
    }
}
