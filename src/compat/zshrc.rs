//! Zero-overhead `~/.zshrc` / `~/.orshrc` startup bridge.
//!
//! Intercepts slow Oh-My-Zsh (`source $ZSH/oh-my-zsh.sh`) and `fzf` (`source <(... fzf --zsh)`)
//! hooks and maps them directly to native pure-Rust modules in < 0.3 ms while executing
//! all user `export`/`alias`/`source`/`function`/`bindkey` definitions faithfully.

use std::fs;
use std::path::{Path, PathBuf};

use crate::compat::omz_dirs::install_omz_dirs;
use crate::compat::omz_git::install_omz_git;
use crate::exec::eval_str_flow;
use crate::fzf::find_fzf_binary;
use crate::jobs::JobTable;
use crate::state::var::VarValue;
use crate::state::ShellState;

/// Returns true if `path` points to Oh-My-Zsh's main loader script (`oh-my-zsh.sh`).
pub fn is_omz_script_path(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name == "oh-my-zsh.sh")
}

/// Inspects an unexpanded simple command's words for `source <(... fzf --zsh)` (or `--bash`)
/// and activates native `fzf` integration directly without forking `fzf`.
pub fn try_intercept_fast_source(words: &[String], state: &mut ShellState) -> bool {
    if words.len() != 2 {
        return false;
    }
    if words[0] != "source" && words[0] != "." {
        return false;
    }
    let arg = words[1].trim();
    if arg.starts_with("<(")
        && arg.ends_with(')')
        && arg.contains("fzf")
        && (arg.contains("--zsh") || arg.contains("--bash"))
    {
        state.fzf_enabled = true;
        return true;
    }
    false
}

/// Activates native Rust equivalents for Oh-My-Zsh (`ZSH_THEME`, `plugins=(...)`, dir aliases).
pub fn activate_omz(state: &mut ShellState, jobs: &mut JobTable) {
    state.options.expand_aliases = true;
    state.options.autocd = true;

    if let Some(theme) = state.get_var_str("ZSH_THEME").filter(|s| !s.is_empty()) {
        state.zsh_theme = theme;
    } else if state.zsh_theme.is_empty() {
        state.zsh_theme = "ys".to_owned();
    }

    install_omz_dirs(state);

    let plugins = extract_plugins_list(state);
    state.omz_plugins = plugins.clone();
    for plugin in &plugins {
        match plugin.as_str() {
            "git" => install_omz_git(state, jobs),
            "zsh-autosuggestions" => state.autosuggest_enabled = true,
            "fzf" => state.fzf_enabled = true,
            _ => {}
        }
    }
}

fn extract_plugins_list(state: &ShellState) -> Vec<String> {
    let Some(entry) = state.scopes.get("plugins") else {
        return Vec::new();
    };
    match &entry.value {
        VarValue::Indexed(map) => map.values().cloned().collect(),
        VarValue::Scalar(s) => s.split_whitespace().map(ToOwned::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Resolves the primary RC file to load: `~/.orshrc` -> `~/.zshrc` -> `~/.bashrc`.
pub fn resolve_rc_file(home: &Path) -> Option<PathBuf> {
    for name in [".orshrc", ".zshrc", ".bashrc"] {
        let cand = home.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Loads interactive/login startup configuration files (`~/.zshenv`, `~/.orshrc` or `~/.zshrc`).
pub fn load_startup_rc(state: &mut ShellState, jobs: &mut JobTable, norc: bool, login: bool) {
    if norc {
        return;
    }
    let home = state
        .get_var_str("HOME")
        .or_else(|| std::env::var("HOME").ok())
        .map(PathBuf::from);
    let Some(home_dir) = home else {
        return;
    };

    // Enable aliases & sensible interactive defaults before sourcing rc files.
    state.options.expand_aliases = true;
    state.autosuggest_enabled = true;
    if state.zsh_theme.is_empty() {
        state.zsh_theme = "ys".to_owned();
    }

    if login {
        let profile = home_dir.join(".orsh_profile");
        if profile.is_file() {
            source_file_silent(&profile, state, jobs);
        }
    }

    let zshenv = home_dir.join(".zshenv");
    if zshenv.is_file() {
        source_file_silent(&zshenv, state, jobs);
    }

    if let Some(rc_path) = resolve_rc_file(&home_dir) {
        source_file_silent(&rc_path, state, jobs);
    }

    // Auto-enable native fzf widgets when fzf binary exists unless explicitly disabled.
    if !state.fzf_enabled
        && state.get_var_str("ORSH_DISABLE_FZF").as_deref() != Some("1")
        && find_fzf_binary(state).is_some()
    {
        state.fzf_enabled = true;
    }

    // Reset startup status so the initial prompt starts clean (`$? == 0`).
    state.last_status = 0;
}

fn source_file_silent(path: &Path, state: &mut ShellState, jobs: &mut JobTable) {
    let Ok(content) = fs::read_to_string(path) else {
        return;
    };
    let _ = eval_str_flow(&content, state, jobs);
}
