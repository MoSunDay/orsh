//! Filesystem path completion, tool subcommand/flag tables (`cargo`, `docker`, `kubectl`,
//! `systemctl`, `tmux`, `orsh`), tmux session discovery, and builtin/git command tables.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::complete::providers::{filter_and_rank, Candidate, CandidateKind};
use crate::fzf::shell_quote;

pub const BUILTIN_NAMES: &[&str] = &[
    ".",
    ":",
    "[",
    "alias",
    "bg",
    "bind",
    "bindkey",
    "break",
    "builtin",
    "cd",
    "command",
    "compgen",
    "complete",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "mapfile",
    "popd",
    "print",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "setopt",
    "shift",
    "shopt",
    "source",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "unsetopt",
    "wait",
    "zle",
];

pub fn is_git_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "git"
            | "g"
            | "gco"
            | "gcb"
            | "gsw"
            | "gswc"
            | "gb"
            | "gba"
            | "gbd"
            | "gbD"
            | "gm"
            | "gma"
            | "grb"
            | "grbi"
            | "gp"
            | "gpf"
            | "gpsup"
            | "gl"
            | "gup"
            | "gf"
            | "gfa"
            | "gd"
            | "gds"
            | "glog"
            | "glol"
            | "grh"
            | "grhh"
    )
}

/// Completes filesystem paths supporting `~/` expansion, hidden-dot rules, and space quoting.
pub fn complete_paths(
    token: &str,
    cwd: &Path,
    home: Option<&str>,
    dirs_only: bool,
) -> Vec<Candidate> {
    let (dir_prefix, file_prefix) = match token.rfind('/') {
        Some(idx) => (&token[..=idx], &token[idx + 1..]),
        None => ("", token),
    };

    let search_dir = if dir_prefix.is_empty() {
        cwd.to_path_buf()
    } else if let Some(rest) = dir_prefix.strip_prefix("~/") {
        home.map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| PathBuf::from(dir_prefix))
    } else if dir_prefix == "~" {
        home.map(PathBuf::from).unwrap_or_else(|| cwd.to_path_buf())
    } else if dir_prefix.starts_with('/') {
        PathBuf::from(dir_prefix)
    } else {
        cwd.join(dir_prefix)
    };

    let show_hidden = file_prefix.starts_with('.');
    let Ok(rd) = fs::read_dir(&search_dir) else {
        return Vec::new();
    };

    let mut raw = Vec::new();
    for ent in rd.flatten() {
        let fname = ent.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let meta = fs::metadata(ent.path()).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        if dirs_only && !is_dir {
            continue;
        }
        let is_exec = !is_dir
            && meta
                .as_ref()
                .is_some_and(|m| (m.permissions().mode() & 0o111) != 0);
        let kind = if is_dir {
            CandidateKind::Dir
        } else if is_exec {
            CandidateKind::Exec
        } else {
            CandidateKind::File
        };
        let mut full = format!("{dir_prefix}{name}");
        if is_dir {
            full.push('/');
        }
        let value = if full.contains(' ') {
            shell_quote(&full)
        } else {
            full
        };
        let display = if is_dir {
            format!("{name}/")
        } else {
            name.to_owned()
        };
        raw.push(Candidate {
            value,
            display,
            desc: None,
            kind,
            append_space: !is_dir,
        });
    }

    filter_and_rank(raw.into_iter(), token)
}

/// Subcommand and flag completion for common CLI tools.
pub fn complete_known_tool(cmd: &str, prev_args: &[&str], cur: &str) -> Option<Vec<Candidate>> {
    let table: &[&str] = match cmd {
        "cargo" if prev_args.is_empty() => &[
            "build",
            "check",
            "clean",
            "clippy",
            "doc",
            "fmt",
            "init",
            "install",
            "new",
            "run",
            "test",
            "update",
            "--version",
            "--help",
        ],
        "cargo" if cur.starts_with('-') => &[
            "--release",
            "--all-targets",
            "--workspace",
            "--package",
            "--bin",
            "--lib",
            "--test",
            "--nocapture",
            "--features",
            "--offline",
            "--locked",
        ],
        "docker" if prev_args.is_empty() => &[
            "attach", "build", "compose", "cp", "exec", "images", "inspect", "kill", "logs",
            "network", "ps", "pull", "push", "rm", "rmi", "run", "start", "stop", "volume",
        ],
        "kubectl" if prev_args.is_empty() => &[
            "apply",
            "config",
            "create",
            "delete",
            "describe",
            "edit",
            "exec",
            "get",
            "logs",
            "patch",
            "port-forward",
            "rollout",
            "scale",
            "top",
        ],
        "systemctl" if prev_args.is_empty() => &[
            "daemon-reload",
            "disable",
            "enable",
            "is-active",
            "list-units",
            "reload",
            "restart",
            "start",
            "status",
            "stop",
        ],
        "tmux" if prev_args.is_empty() => &[
            "attach",
            "attach-session",
            "detach",
            "kill-server",
            "kill-session",
            "list-sessions",
            "ls",
            "new",
            "new-session",
            "rename-session",
            "switch-client",
        ],
        "tmux" if prev_args.last() == Some(&"-t") => {
            let sessions = list_tmux_sessions();
            return Some(filter_and_rank(
                sessions
                    .iter()
                    .map(|s| Candidate::plain(s, CandidateKind::Session)),
                cur,
            ));
        }
        "orsh" if cur.starts_with('-') => &[
            "-c",
            "-i",
            "-l",
            "--login",
            "-s",
            "--norc",
            "-V",
            "--version",
            "-h",
            "--help",
        ],
        _ => return None,
    };

    let cands = table.iter().map(|&item| {
        let kind = if item.starts_with('-') {
            CandidateKind::Flag
        } else {
            CandidateKind::Command
        };
        Candidate::plain(item, kind)
    });
    Some(filter_and_rank(cands, cur))
}

/// Lists live tmux sessions cleanly (empty vec if tmux is unavailable or no server running).
pub fn list_tmux_sessions() -> Vec<String> {
    Command::new("tmux")
        .args(["list-sessions", "-F", "#S"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
