//! Native `fzf` interactive widgets:
//! - `Ctrl+R`: deduplicated in-memory history search (`--read0 --print0` for multiline safety)
//! - `Ctrl+T`: multi-select file insertion with shell quoting
//! - `Alt+C`: fuzzy subdirectory navigation (`cd` + prompt refresh)

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::builtins::core::cmd_cd;
use crate::fzf::native_ui::NativeFzfConfig;
use crate::fzf::{run_fzf_picker, shell_quote, FzfResult};
use crate::history::History;
use crate::line_editor::buffer::EditBuffer;
use crate::state::ShellState;

const DEFAULT_SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv", "__pycache__"];
const MAX_WALK_ITEMS: usize = 40_000;
const MAX_WALK_DEPTH: usize = 8;

/// Builds a NUL-delimited deduplicated reverse-chronological history payload in memory.
pub fn build_history_fzf_payload(history: &History) -> Vec<u8> {
    let items = history.unique_recent();
    let total_bytes: usize = items.iter().map(|s| s.len() + 1).sum();
    let mut out = Vec::with_capacity(total_bytes);
    for cmd in items {
        out.extend_from_slice(cmd.as_bytes());
        out.push(0);
    }
    out
}

/// `Ctrl+R` widget: fuzzy-searches in-memory deduplicated history via `fzf`,
/// replacing `buf` on selection or leaving `buf` intact on Esc/Ctrl+C.
/// Falls back to built-in reverse substring search when `fzf` is not installed.
pub fn fzf_history_widget(buf: &mut EditBuffer, history: &History, state: &ShellState) -> bool {
    let candidates: Vec<String> = history
        .unique_recent()
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
    if candidates.is_empty() {
        return false;
    }
    let query = buf.text().to_owned();
    let cfg = NativeFzfConfig {
        prompt: "HIST> ".to_owned(),
        initial_query: query.clone(),
        multi: false,
        max_height: 12,
        preserve_order_tiebreak: true,
    };
    let mut extra = vec![
        "--height=40%".to_owned(),
        "--layout=reverse".to_owned(),
        "--scheme=history".to_owned(),
        "--tiebreak=index".to_owned(),
        "--read0".to_owned(),
        "--print0".to_owned(),
        "+m".to_owned(),
    ];
    if !query.is_empty() {
        extra.push(format!("--query={query}"));
    }

    match run_fzf_picker(
        state,
        &candidates,
        &cfg,
        Some("FZF_CTRL_R_OPTS"),
        &extra,
        true,
    ) {
        FzfResult::Selected(mut items) => {
            if let Some(chosen) = items.pop() {
                buf.set_text(chosen);
                return true;
            }
            false
        }
        FzfResult::Cancelled => false,
        FzfResult::Unavailable => fallback_history_search(buf, history),
    }
}

/// Built-in reverse substring search fallback when `fzf` binary is unavailable.
pub fn fallback_history_search(buf: &mut EditBuffer, history: &History) -> bool {
    let q = buf.text();
    for cmd in history.unique_recent() {
        if q.is_empty() || (cmd.contains(q) && cmd != q) {
            buf.set_text(cmd.to_owned());
            return true;
        }
    }
    false
}

/// `Ctrl+T` widget: multi-select file finder inserting shell-quoted paths at cursor.
pub fn fzf_file_widget(buf: &mut EditBuffer, state: &ShellState) -> bool {
    let cwd = current_cwd(state);
    let custom_cmd = state
        .get_var_str("FZF_CTRL_T_COMMAND")
        .or_else(|| state.get_var_str("FZF_DEFAULT_COMMAND"))
        .filter(|s| !s.trim().is_empty());

    let candidates: Vec<String> = match custom_cmd {
        Some(cmd) => run_candidate_command(&cmd, &cwd)
            .lines()
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        None => collect_fs_candidates(&cwd, false, MAX_WALK_DEPTH, MAX_WALK_ITEMS),
    };
    if candidates.is_empty() {
        return false;
    }

    let cfg = NativeFzfConfig {
        prompt: "FILE> ".to_owned(),
        initial_query: String::new(),
        multi: true,
        max_height: 12,
        preserve_order_tiebreak: false,
    };
    let extra = vec![
        "--height=40%".to_owned(),
        "--layout=reverse".to_owned(),
        "-m".to_owned(),
    ];
    match run_fzf_picker(
        state,
        &candidates,
        &cfg,
        Some("FZF_CTRL_T_OPTS"),
        &extra,
        false,
    ) {
        FzfResult::Selected(items) => {
            let quoted: Vec<String> = items.iter().map(|s| shell_quote(s)).collect();
            let mut insertion = quoted.join(" ");
            if !buf.is_empty()
                && buf.cursor() > 0
                && !buf.text()[..buf.cursor()].ends_with(char::is_whitespace)
            {
                insertion.insert(0, ' ');
            }
            insertion.push(' ');
            buf.insert_str(&insertion);
            true
        }
        FzfResult::Cancelled | FzfResult::Unavailable => false,
    }
}

/// `Alt+C` widget: fuzzy subdirectory selector that `cd`s into the chosen folder.
pub fn fzf_cd_widget(state: &mut ShellState) -> bool {
    let cwd = current_cwd(state);
    let custom_cmd = state
        .get_var_str("FZF_ALT_C_COMMAND")
        .filter(|s| !s.trim().is_empty());

    let candidates: Vec<String> = match custom_cmd {
        Some(cmd) => run_candidate_command(&cmd, &cwd)
            .lines()
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        None => collect_fs_candidates(&cwd, true, MAX_WALK_DEPTH, MAX_WALK_ITEMS),
    };
    if candidates.is_empty() {
        return false;
    }

    let cfg = NativeFzfConfig {
        prompt: "CD> ".to_owned(),
        initial_query: String::new(),
        multi: false,
        max_height: 12,
        preserve_order_tiebreak: false,
    };
    let extra = vec![
        "--height=40%".to_owned(),
        "--layout=reverse".to_owned(),
        "+m".to_owned(),
    ];
    match run_fzf_picker(
        state,
        &candidates,
        &cfg,
        Some("FZF_ALT_C_OPTS"),
        &extra,
        false,
    ) {
        FzfResult::Selected(mut items) => {
            if let Some(target) = items.pop() {
                let _ = cmd_cd(&[target], state);
                return true;
            }
            false
        }
        FzfResult::Cancelled | FzfResult::Unavailable => false,
    }
}

/// Pure-Rust breadth-first directory walker (zero `find` fork), skipping VCS/build noise.
pub fn collect_fs_candidates(
    root: &Path,
    dirs_only: bool,
    max_depth: usize,
    max_items: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), 0));

    while let Some((dir, rel_prefix, depth)) = queue.pop_front() {
        if depth >= max_depth || out.len() >= max_items {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<(String, PathBuf, bool)> = Vec::new();
        for ent in rd.flatten() {
            let fname = ent.file_name();
            let Some(name) = fname.to_str() else {
                continue;
            };
            if DEFAULT_SKIP_DIRS.contains(&name) {
                continue;
            }
            let Ok(ft) = ent.file_type() else {
                continue;
            };
            entries.push((name.to_owned(), ent.path(), ft.is_dir()));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));

        for (name, path, is_dir) in entries {
            if out.len() >= max_items {
                break;
            }
            let rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };
            if is_dir {
                out.push(rel.clone());
                queue.push_back((path, rel, depth + 1));
            } else if !dirs_only {
                out.push(rel);
            }
        }
    }
    out
}

fn current_cwd(state: &ShellState) -> PathBuf {
    state
        .get_var_str("PWD")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn run_candidate_command(cmd: &str, cwd: &Path) -> String {
    Command::new("/bin/sh")
        .args(["-c", cmd])
        .current_dir(cwd)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}
