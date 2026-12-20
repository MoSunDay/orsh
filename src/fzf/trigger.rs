//! `**<Tab>` context-aware `fzf` completion trigger (customizable via `$FZF_COMPLETION_TRIGGER`).
//!
//! Supports files/dirs, `cd` dirs-only, `kill` `/proc` PIDs, `ssh`/`scp` hosts,
//! and `export`/`unset` environment variables — all collected in pure Rust without extra forks.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::fzf::native_ui::NativeFzfConfig;
use crate::fzf::widgets::collect_fs_candidates;
use crate::fzf::{run_fzf_picker, shell_quote, FzfResult};
use crate::line_editor::buffer::EditBuffer;
use crate::state::ShellState;

/// Detected `**` trigger context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerKind {
    Files { base_dir: String, prefix: String },
    Dirs { base_dir: String, prefix: String },
    KillPid { prefix: String },
    SshHost { prefix: String },
    EnvVar { prefix: String },
}

/// Parsed trigger match with replacement range in the edit buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerMatch {
    pub replace_start: usize,
    pub replace_end: usize,
    pub kind: TriggerKind,
}

/// Inspects `line_before_cursor` for a trailing `trigger` (default `"**"`).
pub fn detect_trigger(line_before_cursor: &str, trigger: &str) -> Option<TriggerMatch> {
    if trigger.is_empty() {
        return None;
    }
    // Locate current whitespace-delimited token ending at cursor.
    let token_start = line_before_cursor
        .rfind(|c: char| c.is_ascii_whitespace())
        .map(|idx| idx + 1)
        .unwrap_or(0);
    let token = &line_before_cursor[token_start..];
    let before_trig = token.strip_suffix(trigger)?;

    // Determine command name (first token of the last pipeline/list segment).
    let seg_start = line_before_cursor[..token_start]
        .rfind([';', '|', '&'])
        .map(|i| i + 1)
        .unwrap_or(0);
    let cmd_word = line_before_cursor[seg_start..token_start]
        .split_whitespace()
        .next()
        .unwrap_or("");
    let cmd_base = Path::new(cmd_word)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd_word);

    let kind = match cmd_base {
        "cd" | "pushd" | "rmdir" => {
            let (base_dir, prefix) = split_path_prefix(before_trig);
            TriggerKind::Dirs { base_dir, prefix }
        }
        "kill" => TriggerKind::KillPid {
            prefix: before_trig.to_owned(),
        },
        "ssh" | "scp" | "sftp" | "rsync" | "telnet" | "ping" => TriggerKind::SshHost {
            prefix: before_trig.to_owned(),
        },
        "export" | "unset" | "printenv" => TriggerKind::EnvVar {
            prefix: before_trig.to_owned(),
        },
        _ => {
            let (base_dir, prefix) = split_path_prefix(before_trig);
            TriggerKind::Files { base_dir, prefix }
        }
    };

    Some(TriggerMatch {
        replace_start: token_start,
        replace_end: line_before_cursor.len(),
        kind,
    })
}

fn split_path_prefix(raw: &str) -> (String, String) {
    if raw.is_empty() {
        return (String::new(), String::new());
    }
    if let Some(slash) = raw.rfind('/') {
        (raw[..=slash].to_owned(), raw[slash + 1..].to_owned())
    } else {
        (String::new(), raw.to_owned())
    }
}

/// Collects running Linux processes directly from `/proc` (zero `ps` fork).
pub fn collect_proc_pids() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir("/proc") else {
        return out;
    };
    let mut rows: Vec<(u32, String)> = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        let Ok(pid) = s.parse::<u32>() else {
            continue;
        };
        let p = ent.path();
        let cmdline = fs::read(p.join("cmdline"))
            .ok()
            .map(|b| {
                b.split(|&c| c == 0)
                    .filter(|seg| !seg.is_empty())
                    .map(|seg| String::from_utf8_lossy(seg).into_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|c| !c.is_empty())
            .or_else(|| {
                fs::read_to_string(p.join("comm"))
                    .ok()
                    .map(|c| c.trim().to_owned())
            })
            .unwrap_or_default();
        if !cmdline.is_empty() {
            rows.push((pid, cmdline));
        }
    }
    rows.sort_unstable_by_key(|(pid, _)| *pid);
    for (pid, cmd) in rows {
        out.push(format!("{pid:>7}  {cmd}"));
    }
    out
}

/// Collects unique SSH hostnames from `~/.ssh/config`, `~/.ssh/known_hosts`, and `/etc/hosts`.
pub fn collect_ssh_hosts(home: Option<&str>) -> Vec<String> {
    let mut hosts = BTreeSet::new();
    if let Some(h) = home {
        let ssh_dir = PathBuf::from(h).join(".ssh");
        if let Ok(cfg) = fs::read_to_string(ssh_dir.join("config")) {
            parse_ssh_config_hosts(&cfg, &mut hosts);
        }
        if let Ok(kh) = fs::read_to_string(ssh_dir.join("known_hosts")) {
            parse_known_hosts(&kh, &mut hosts);
        }
    }
    if let Ok(etc) = fs::read_to_string("/etc/hosts") {
        parse_etc_hosts(&etc, &mut hosts);
    }
    hosts.into_iter().collect()
}

pub fn parse_ssh_config_hosts(text: &str, out: &mut BTreeSet<String>) {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        if key.eq_ignore_ascii_case("host") {
            for pat in parts {
                if !pat.contains('*') && !pat.contains('?') && !pat.starts_with('!') {
                    out.insert(pat.to_owned());
                }
            }
        }
    }
}

fn parse_known_hosts(text: &str, out: &mut BTreeSet<String>) {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') {
            continue;
        }
        if let Some(first) = line.split_whitespace().next() {
            for host in first.split(',') {
                let clean = host
                    .trim_start_matches('[')
                    .split(']')
                    .next()
                    .unwrap_or(host);
                if !clean.is_empty() && !clean.contains('*') {
                    out.insert(clean.to_owned());
                }
            }
        }
    }
}

pub fn parse_etc_hosts(text: &str, out: &mut BTreeSet<String>) {
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let _ip = parts.next();
        for name in parts {
            if !name.is_empty() {
                out.insert(name.to_owned());
            }
        }
    }
}

/// Collects sorted shell variable names from `ShellState` scopes.
pub fn collect_env_vars(state: &ShellState) -> Vec<String> {
    let mut names = BTreeSet::new();
    for frame in &state.scopes.frames {
        for k in frame.keys() {
            names.insert(k.clone());
        }
    }
    names.into_iter().collect()
}

/// Executes `**<Tab>` trigger completion via `fzf`, updating `buf` on selection.
/// Returns `true` if a trigger matched (even if cancelled), `false` to fall back to normal Tab.
pub fn run_trigger_completion(buf: &mut EditBuffer, state: &ShellState) -> bool {
    let trigger = state
        .get_var_str("FZF_COMPLETION_TRIGGER")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "**".to_owned());
    let before = &buf.text()[..buf.cursor()];
    let Some(m) = detect_trigger(before, &trigger) else {
        return false;
    };

    let home = state.get_var_str("HOME");
    let (candidates, query, multi, extract_first_field, prefix_base) = match &m.kind {
        TriggerKind::Files { base_dir, prefix } => {
            let root = expand_base_dir(base_dir, home.as_deref(), state);
            let list = collect_fs_candidates(&root, false, 6, 20_000);
            (list, prefix.clone(), true, false, base_dir.clone())
        }
        TriggerKind::Dirs { base_dir, prefix } => {
            let root = expand_base_dir(base_dir, home.as_deref(), state);
            let list = collect_fs_candidates(&root, true, 6, 20_000);
            (list, prefix.clone(), false, false, base_dir.clone())
        }
        TriggerKind::KillPid { prefix } => (
            collect_proc_pids(),
            prefix.clone(),
            true,
            true,
            String::new(),
        ),
        TriggerKind::SshHost { prefix } => (
            collect_ssh_hosts(home.as_deref()),
            prefix.clone(),
            false,
            false,
            String::new(),
        ),
        TriggerKind::EnvVar { prefix } => (
            collect_env_vars(state),
            prefix.clone(),
            false,
            false,
            String::new(),
        ),
    };

    if candidates.is_empty() {
        return true;
    }
    let cfg = NativeFzfConfig {
        prompt: "**> ".to_owned(),
        initial_query: query.clone(),
        multi,
        max_height: 12,
        preserve_order_tiebreak: false,
    };
    let mut extra = vec!["--height=40%".to_owned(), "--layout=reverse".to_owned()];
    if multi {
        extra.push("-m".to_owned());
    } else {
        extra.push("+m".to_owned());
    }
    if !query.is_empty() {
        extra.push(format!("--query={query}"));
    }

    if let FzfResult::Selected(items) = run_fzf_picker(
        state,
        &candidates,
        &cfg,
        Some("FZF_COMPLETION_OPTS"),
        &extra,
        false,
    ) {
        let formatted: Vec<String> = items
            .into_iter()
            .map(|item| {
                if extract_first_field {
                    item.split_whitespace().next().unwrap_or("").to_owned()
                } else {
                    let joined = format!("{prefix_base}{item}");
                    shell_quote(&joined)
                }
            })
            .collect();
        let replacement = format!("{} ", formatted.join(" "));
        buf.replace_range(m.replace_start, m.replace_end, &replacement);
    }
    true
}

fn expand_base_dir(base_dir: &str, home: Option<&str>, state: &ShellState) -> PathBuf {
    if base_dir.is_empty() {
        return state
            .get_var_str("PWD")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = base_dir.strip_prefix("~/") {
        if let Some(h) = home {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(base_dir)
}
