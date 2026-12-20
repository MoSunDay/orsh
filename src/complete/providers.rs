//! Context-aware Tab completion dispatcher (commands, `$VAR`, `git`, `cd`, `ssh`, `kill`,
//! `export`/`unset`, tool subcommands/flags, tmux `ag`/`ar`/`ad`, and filesystem paths).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::complete::git_comp::complete_git;
use crate::complete::path_cache::{normalize_tolerant, PathExecCache};
use crate::complete::progcomp::{complete_programmable_mut, complete_programmable_static};
use crate::complete::tools::{
    complete_known_tool, complete_paths, is_git_cmd, list_tmux_sessions, BUILTIN_NAMES,
};
use crate::fzf::trigger::{collect_env_vars, collect_proc_pids, collect_ssh_hosts};
use crate::jobs::JobTable;
use crate::state::ShellState;

/// Visual category for colored completion menu rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateKind {
    Command,
    Alias,
    Function,
    Builtin,
    Dir,
    File,
    Exec,
    Var,
    Branch,
    Flag,
    Host,
    Pid,
    Session,
}

impl CandidateKind {
    pub fn ansi_color(self) -> &'static str {
        match self {
            Self::Dir => "\x1b[1;34m",
            Self::Exec | Self::Command => "\x1b[32m",
            Self::Alias | Self::Builtin | Self::Function => "\x1b[1;32m",
            Self::Branch => "\x1b[36m",
            Self::Flag => "\x1b[33m",
            Self::Var => "\x1b[35m",
            Self::Host | Self::Session => "\x1b[1;36m",
            Self::Pid => "\x1b[31m",
            Self::File => "\x1b[0m",
        }
    }
}

/// Single completion candidate returned by providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub value: String,
    pub display: String,
    pub desc: Option<&'static str>,
    pub kind: CandidateKind,
    pub append_space: bool,
}

impl Candidate {
    pub fn plain(value: &str, kind: CandidateKind) -> Self {
        Self {
            value: value.to_owned(),
            display: value.to_owned(),
            desc: None,
            kind,
            append_space: kind != CandidateKind::Dir,
        }
    }

    pub fn flag(value: &str) -> Self {
        Self::plain(value, CandidateKind::Flag)
    }

    pub fn with_desc(value: &str, kind: CandidateKind, desc: &'static str) -> Self {
        Self {
            value: value.to_owned(),
            display: value.to_owned(),
            desc: Some(desc),
            kind,
            append_space: true,
        }
    }
}

/// Parsed cursor token and surrounding command context.
#[derive(Debug, Clone)]
pub struct TokenContext<'a> {
    pub replace_start: usize,
    pub replace_end: usize,
    pub token: &'a str,
    pub cmd: Option<&'a str>,
    pub prev_args: Vec<&'a str>,
}

/// Extracts the active token under `cursor` and the command segment preceding it.
pub fn parse_token_context(line: &str, cursor: usize) -> TokenContext<'_> {
    let before = &line[..cursor.min(line.len())];
    let seg_start = before.rfind([';', '|', '&']).map(|i| i + 1).unwrap_or(0);
    let seg = &before[seg_start..];
    let token_rel_start = seg
        .rfind(|c: char| c.is_ascii_whitespace())
        .map(|i| i + 1)
        .unwrap_or(0);
    let replace_start = seg_start + token_rel_start;
    let token = &before[replace_start..];

    let mut words: Vec<&str> = seg[..token_rel_start].split_whitespace().collect();
    while let Some(&first) = words.first() {
        let is_assign = first.contains('=') && !first.starts_with('=');
        if is_assign
            || matches!(
                first,
                "sudo" | "env" | "command" | "builtin" | "nohup" | "time"
            )
        {
            words.remove(0);
        } else {
            break;
        }
    }

    let (cmd, prev_args) = if words.is_empty() {
        (None, Vec::new())
    } else {
        (Some(words[0]), words[1..].to_vec())
    };

    TokenContext {
        replace_start,
        replace_end: before.len(),
        token,
        cmd,
        prev_args,
    }
}

/// Filters and ranks candidates: exact prefix matches first, then case/hyphen-tolerant matches.
pub fn filter_and_rank<I: Iterator<Item = Candidate>>(items: I, prefix: &str) -> Vec<Candidate> {
    let mut exact = Vec::new();
    let mut tolerant = Vec::new();
    let mut seen = BTreeSet::new();
    let norm_p = normalize_tolerant(prefix);

    for c in items {
        if !seen.insert(c.value.clone()) {
            continue;
        }
        if prefix.is_empty() || c.value.starts_with(prefix) {
            exact.push(c);
        } else if normalize_tolerant(&c.value).starts_with(&norm_p) {
            tolerant.push(c);
        }
    }
    exact.sort_unstable_by(|a, b| a.value.cmp(&b.value));
    tolerant.sort_unstable_by(|a, b| a.value.cmp(&b.value));
    exact.extend(tolerant);
    exact
}

/// Full context-aware completion dispatcher including mutable `-F` completion functions.
pub fn generate_candidates_mut(
    ctx: &TokenContext<'_>,
    line: &str,
    cursor: usize,
    state: &mut ShellState,
    jobs: &mut JobTable,
    path_cache: &mut PathExecCache,
) -> Vec<Candidate> {
    if let Some(var_cands) = try_complete_variable(ctx.token, state) {
        return var_cands;
    }
    if ctx.cmd.is_some() {
        if let Some(prog) = complete_programmable_mut(ctx, line, cursor, state, jobs, path_cache) {
            return prog;
        }
    }
    generate_candidates_builtin(ctx, state, path_cache)
}

/// Main read-only context-aware completion dispatcher.
pub fn generate_candidates(
    ctx: &TokenContext<'_>,
    state: &ShellState,
    path_cache: &mut PathExecCache,
) -> Vec<Candidate> {
    if let Some(var_cands) = try_complete_variable(ctx.token, state) {
        return var_cands;
    }
    if ctx.cmd.is_some() {
        if let Some(prog) = complete_programmable_static(ctx, state, path_cache) {
            return prog;
        }
    }
    generate_candidates_builtin(ctx, state, path_cache)
}

fn generate_candidates_builtin(
    ctx: &TokenContext<'_>,
    state: &ShellState,
    path_cache: &mut PathExecCache,
) -> Vec<Candidate> {
    let cwd = current_cwd(state);
    let home = state.get_var_str("HOME");

    if ctx.cmd.is_none() {
        if ctx.token.contains('/') || ctx.token.starts_with('~') {
            return complete_paths(ctx.token, &cwd, home.as_deref(), false);
        }
        return complete_command_word(ctx.token, &cwd, state, path_cache);
    }

    let cmd_raw = ctx.cmd.unwrap_or("");
    let cmd = Path::new(cmd_raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd_raw);

    if is_git_cmd(cmd) {
        let git_cands = complete_git(cmd, &ctx.prev_args, ctx.token, &cwd);
        if !git_cands.is_empty() {
            return git_cands;
        }
    }

    match cmd {
        "cd" | "pushd" | "rmdir" => return complete_paths(ctx.token, &cwd, home.as_deref(), true),
        "ssh" | "scp" | "sftp" | "rsync" | "ping" | "telnet" if !ctx.token.starts_with('-') => {
            let hosts = collect_ssh_hosts(home.as_deref());
            let mut cands = filter_and_rank(
                hosts
                    .iter()
                    .map(|h| Candidate::plain(h, CandidateKind::Host)),
                ctx.token,
            );
            if matches!(cmd, "scp" | "rsync") {
                cands.extend(complete_paths(ctx.token, &cwd, home.as_deref(), false));
            }
            if !cands.is_empty() {
                return cands;
            }
        }
        "kill" if !ctx.token.starts_with('-') => {
            let rows = collect_proc_pids();
            let raw = rows.into_iter().filter_map(|line| {
                let mut sp = line.split_whitespace();
                let pid = sp.next()?.to_owned();
                let rest: String = sp.collect::<Vec<_>>().join(" ");
                let short = if rest.len() > 28 { &rest[..28] } else { &rest };
                Some(Candidate {
                    display: format!("{pid} ({short})"),
                    value: pid,
                    desc: None,
                    kind: CandidateKind::Pid,
                    append_space: true,
                })
            });
            return filter_and_rank(raw, ctx.token);
        }
        "export" | "unset" | "declare" | "local" | "readonly" | "typeset"
            if !ctx.token.starts_with('-') =>
        {
            let vars = collect_env_vars(state);
            return filter_and_rank(
                vars.iter().map(|v| Candidate::plain(v, CandidateKind::Var)),
                ctx.token,
            );
        }
        "ag" | "ar" | "ad" => {
            let sessions = list_tmux_sessions();
            if !sessions.is_empty() {
                return filter_and_rank(
                    sessions
                        .iter()
                        .map(|s| Candidate::plain(s, CandidateKind::Session)),
                    ctx.token,
                );
            }
        }
        _ => {}
    }

    if let Some(tool_cands) = complete_known_tool(cmd, &ctx.prev_args, ctx.token) {
        if !tool_cands.is_empty() {
            return tool_cands;
        }
    }

    complete_paths(ctx.token, &cwd, home.as_deref(), false)
}

fn try_complete_variable(token: &str, state: &ShellState) -> Option<Vec<Candidate>> {
    let (prefix_sigil, var_prefix, suffix_brace) = if let Some(rest) = token.strip_prefix("${") {
        ("${", rest, "}")
    } else {
        ("$", token.strip_prefix('$')?, "")
    };
    let vars = collect_env_vars(state);
    let raw = vars.into_iter().map(|name| Candidate {
        value: format!("{prefix_sigil}{name}{suffix_brace}"),
        display: format!("${name}"),
        desc: None,
        kind: CandidateKind::Var,
        append_space: false,
    });
    let full_prefix = format!("{prefix_sigil}{var_prefix}");
    Some(filter_and_rank(raw, &full_prefix))
}

fn complete_command_word(
    prefix: &str,
    cwd: &Path,
    state: &ShellState,
    path_cache: &mut PathExecCache,
) -> Vec<Candidate> {
    let mut raw = Vec::new();
    for k in state.aliases.keys() {
        raw.push(Candidate::plain(k, CandidateKind::Alias));
    }
    for k in state.functions.keys() {
        raw.push(Candidate::plain(k, CandidateKind::Function));
    }
    for &b in BUILTIN_NAMES {
        raw.push(Candidate::plain(b, CandidateKind::Builtin));
    }
    let path_var = state
        .get_var_str("PATH")
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    for exe in path_cache.matching(&path_var, prefix) {
        raw.push(Candidate::plain(&exe, CandidateKind::Command));
    }
    if let Ok(rd) = fs::read_dir(cwd) {
        for ent in rd.flatten() {
            if let Some(name) = ent.file_name().to_str() {
                if !name.starts_with('.') && ent.file_type().is_ok_and(|ft| ft.is_dir()) {
                    raw.push(Candidate {
                        value: format!("{name}/"),
                        display: format!("{name}/"),
                        desc: None,
                        kind: CandidateKind::Dir,
                        append_space: false,
                    });
                }
            }
        }
    }
    filter_and_rank(raw.into_iter(), prefix)
}

fn current_cwd(state: &ShellState) -> PathBuf {
    state
        .get_var_str("PWD")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}
