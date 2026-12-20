//! Candidate word generator backing `compgen` and programmable `complete` specs.

use std::collections::BTreeSet;
use std::path::Path;

use crate::builtins::complete_cmd::CompSpec;
use crate::complete::path_cache::PathExecCache;
use crate::complete::tools::{complete_paths, BUILTIN_NAMES};
use crate::exec::eval_str_flow;
use crate::expand::glob::glob_match;
use crate::expand::pathname::expand_pathname;
use crate::expand::split::shell_quote;
use crate::fzf::trigger::{collect_env_vars, collect_ssh_hosts};
use crate::jobs::JobTable;
use crate::state::var::VarValue;
use crate::state::ShellState;

const SHELL_KEYWORDS: &[&str] = &[
    "!", "[[", "]]", "{", "}", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for",
    "function", "if", "in", "select", "then", "time", "until", "while",
];

const SIGNAL_NAMES: &[&str] = &[
    "SIGABRT", "SIGALRM", "SIGBUS", "SIGCHLD", "SIGCONT", "SIGFPE", "SIGHUP", "SIGILL", "SIGINT",
    "SIGKILL", "SIGPIPE", "SIGQUIT", "SIGSEGV", "SIGSTOP", "SIGTERM", "SIGTRAP", "SIGTSTP",
    "SIGTTIN", "SIGTTOU", "SIGUSR1", "SIGUSR2", "SIGWINCH",
];

/// Generates completion strings for `spec` matching `word` (pure read-only sources only).
pub fn generate_static_from_spec(
    spec: &CompSpec,
    word: &str,
    state: &ShellState,
    path_cache: &mut PathExecCache,
) -> Vec<String> {
    let mut raw = Vec::new();
    let cwd = state
        .get_var_str("PWD")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_owned());
    let home = state.get_var_str("HOME");

    for &f in &spec.short_flags {
        let act = match f {
            'a' => "alias",
            'b' => "builtin",
            'c' => "command",
            'd' => "directory",
            'e' => "export",
            'f' => "file",
            'k' => "keyword",
            'v' => "variable",
            _ => continue,
        };
        collect_action(
            act,
            word,
            Path::new(&cwd),
            home.as_deref(),
            state,
            path_cache,
            &mut raw,
        );
    }
    for act in &spec.actions {
        collect_action(
            act,
            word,
            Path::new(&cwd),
            home.as_deref(),
            state,
            path_cache,
            &mut raw,
        );
    }
    if let Some(wl) = &spec.wordlist {
        for tok in crate::fzf::split_shell_opts(wl) {
            if tok.starts_with(word) {
                raw.push(tok);
            }
        }
    }
    if let Some(pat) = &spec.glob {
        let mut opts = state.options.clone();
        opts.nullglob = true;
        opts.failglob = false;
        if let Ok(paths) = expand_pathname(pat, &opts) {
            for g in paths {
                if g.starts_with(word) {
                    raw.push(g);
                }
            }
        }
    }
    finalize_words(raw, spec, state.options.extglob)
}

/// Full generator supporting `-F func` (via `COMPREPLY`) in addition to static sources.
pub fn generate_from_spec(
    spec: &CompSpec,
    word: &str,
    state: &mut ShellState,
    jobs: Option<&mut JobTable>,
    path_cache: &mut PathExecCache,
) -> Vec<String> {
    let mut raw = Vec::new();
    if let (Some(fn_name), Some(jobs)) = (&spec.function, jobs) {
        if state.functions.contains_key(fn_name) {
            let saved = state.last_status;
            let _ = state.scopes.unset_var("COMPREPLY");
            let call = format!("{fn_name} '' {} ''", shell_quote(word));
            let _ = eval_str_flow(&call, state, jobs);
            state.last_status = saved;
            if let Some(entry) = state.scopes.get("COMPREPLY") {
                match &entry.value {
                    VarValue::Indexed(map) => raw.extend(map.values().cloned()),
                    VarValue::Scalar(s) if !s.is_empty() => raw.push(s.clone()),
                    _ => {}
                }
            }
        }
    }
    let static_items = generate_static_from_spec(spec, word, state, path_cache);
    if !raw.is_empty() {
        let mut combined = finalize_words(raw, spec, state.options.extglob);
        combined.extend(static_items);
        return combined;
    }
    static_items
}

fn finalize_words(raw: Vec<String>, spec: &CompSpec, extglob: bool) -> Vec<String> {
    let pref = spec.prefix.as_deref().unwrap_or("");
    let suff = spec.suffix.as_deref().unwrap_or("");
    let filter = spec.filter_pat.as_deref();
    raw.into_iter()
        .filter(|item| match filter {
            Some(pat) if !pat.is_empty() => {
                if let Some(inc) = pat.strip_prefix('!') {
                    glob_match(inc, item, false, extglob)
                } else {
                    !glob_match(pat, item, false, extglob)
                }
            }
            _ => true,
        })
        .map(|item| format!("{pref}{item}{suff}"))
        .collect()
}

fn collect_action(
    act: &str,
    word: &str,
    cwd: &Path,
    home: Option<&str>,
    state: &ShellState,
    path_cache: &mut PathExecCache,
    out: &mut Vec<String>,
) {
    match act {
        "alias" => out.extend(
            state
                .aliases
                .keys()
                .filter(|k| k.starts_with(word))
                .cloned(),
        ),
        "builtin" | "helptopic" => out.extend(
            BUILTIN_NAMES
                .iter()
                .filter(|b| b.starts_with(word))
                .map(|s| (*s).to_owned()),
        ),
        "function" => out.extend(
            state
                .functions
                .keys()
                .filter(|k| k.starts_with(word))
                .cloned(),
        ),
        "keyword" => out.extend(
            SHELL_KEYWORDS
                .iter()
                .filter(|k| k.starts_with(word))
                .map(|s| (*s).to_owned()),
        ),
        "variable" => out.extend(
            collect_env_vars(state)
                .into_iter()
                .filter(|v| v.starts_with(word)),
        ),
        "export" => {
            let mut names = BTreeSet::new();
            for frame in &state.scopes.frames {
                for (k, entry) in frame {
                    if entry.attrs.is_exported() && k.starts_with(word) {
                        names.insert(k.clone());
                    }
                }
            }
            out.extend(names);
        }
        "shopt" => out.extend(
            state
                .options
                .list_shopts()
                .into_iter()
                .filter(|(k, _)| k.starts_with(word))
                .map(|(k, _)| k.to_owned()),
        ),
        "signal" => out.extend(
            SIGNAL_NAMES
                .iter()
                .filter(|s| s.starts_with(word))
                .map(|s| (*s).to_owned()),
        ),
        "hostname" => out.extend(
            collect_ssh_hosts(home)
                .into_iter()
                .filter(|h| h.starts_with(word)),
        ),
        "file" => out.extend(
            complete_paths(word, cwd, home, false)
                .into_iter()
                .map(|c| c.value.trim_end_matches('/').to_owned()),
        ),
        "directory" => out.extend(
            complete_paths(word, cwd, home, true)
                .into_iter()
                .map(|c| c.value.trim_end_matches('/').to_owned()),
        ),
        "command" => {
            for sub in ["alias", "keyword", "function", "builtin"] {
                collect_action(sub, word, cwd, home, state, path_cache, out);
            }
            let path_var = state
                .get_var_str("PATH")
                .or_else(|| std::env::var("PATH").ok())
                .unwrap_or_default();
            out.extend(path_cache.matching(&path_var, word));
        }
        _ => {}
    }
}
