//! Bash `history` builtin (`[N]`, `-c`, `-d offset`, `-a/-r/-w [file]`, `-s`, `-p`)
//! and `$HISTCONTROL` (`ignorespace`, `ignoredups`, `ignoreboth`, `erasedups`) parsing.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::exec::ExecFlow;
use crate::history::{zsh_fmt, History, HistoryEntry};
use crate::state::ShellState;

/// Interactive Up/Down prefix-search cursor state for `LineEditor`.
#[derive(Debug, Default, Clone)]
pub struct HistoryNav {
    prefix: String,
    saved_line: String,
    cursor_idx: Option<usize>,
}

impl HistoryNav {
    pub fn reset(&mut self) {
        self.prefix.clear();
        self.saved_line.clear();
        self.cursor_idx = None;
    }

    /// Moves one step older matching `current_line`'s prefix.
    pub fn prev(&mut self, history: &History, current_line: &str) -> Option<String> {
        if self.cursor_idx.is_none() {
            self.prefix = current_line.to_owned();
            self.saved_line = current_line.to_owned();
        }
        let mut probe = self.cursor_idx;
        while let Some((idx, cmd)) = history.search_prefix_prev(&self.prefix, probe) {
            self.cursor_idx = Some(idx);
            if cmd != current_line {
                return Some(cmd.to_owned());
            }
            probe = Some(idx);
        }
        None
    }

    /// Moves one step newer matching the active prefix, restoring the original line at the bottom.
    pub fn next(&mut self, history: &History) -> Option<String> {
        let cur = self.cursor_idx?;
        if let Some((idx, cmd)) = history.search_prefix_next(&self.prefix, cur) {
            self.cursor_idx = Some(idx);
            return Some(cmd.to_owned());
        }
        self.cursor_idx = None;
        Some(self.saved_line.clone())
    }
}

impl History {
    /// Appends a single extended-format record to `path` with `O_APPEND`.
    pub fn append_record_to_file(
        &self,
        path: &Path,
        cmd: &str,
        timestamp: u64,
        elapsed: u32,
    ) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        f.write_all(&zsh_fmt::format_extended_record(cmd, timestamp, elapsed))
    }

    /// Rewrites the entire history store to `path` in Zsh extended format.
    pub fn save_to_file(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let mut out = Vec::with_capacity(self.arena.len() + self.entries.len() * 18);
        for e in &self.entries {
            let s = e.start as usize;
            let cmd = &self.arena[s..s + e.len as usize];
            out.extend_from_slice(&zsh_fmt::format_extended_record(
                cmd,
                e.timestamp,
                e.elapsed,
            ));
        }
        fs::write(path, out)
    }

    /// Appends only newly added unsaved entries to `path` (`history -a`).
    pub fn append_unsaved_to_file(&mut self, path: &Path) -> std::io::Result<usize> {
        let start = self.saved_len.min(self.entries.len());
        if start >= self.entries.len() {
            return Ok(0);
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        let mut written = 0usize;
        for e in &self.entries[start..] {
            let s = e.start as usize;
            let cmd = &self.arena[s..s + e.len as usize];
            f.write_all(&zsh_fmt::format_extended_record(
                cmd,
                e.timestamp,
                e.elapsed,
            ))?;
            written += 1;
        }
        self.saved_len = self.entries.len();
        Ok(written)
    }

    /// Reads `path` and appends its entries to the current in-memory list (`history -r`).
    pub fn append_from_file(&mut self, path: &Path) -> std::io::Result<usize> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let before = self.entries.len();
        zsh_fmt::parse_zsh_history_streaming(&bytes, |timestamp, elapsed, cmd| {
            let start = self.arena.len();
            if start + cmd.len() <= u32::MAX as usize {
                self.arena.push_str(cmd);
                self.entries.push(HistoryEntry {
                    start: start as u32,
                    len: cmd.len() as u32,
                    timestamp,
                    elapsed,
                });
            }
        });
        if self.entries.len() > self.config.max_entries {
            let drop_count = self.entries.len() - self.config.max_entries;
            self.entries.drain(0..drop_count);
        }
        self.saved_len = self.entries.len();
        Ok(self.entries.len().saturating_sub(before))
    }
}

/// Parsed Bash `HISTCONTROL` directive flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistControl {
    pub ignore_space: bool,
    pub ignore_dups: bool,
    pub erase_dups: bool,
}

impl HistControl {
    /// Parses colon-separated `HISTCONTROL` value; defaults to `(true, true, false)` when unset.
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(val) = raw else {
            return Self {
                ignore_space: true,
                ignore_dups: true,
                erase_dups: false,
            };
        };
        let mut cfg = Self {
            ignore_space: false,
            ignore_dups: false,
            erase_dups: false,
        };
        for tok in val.split(':') {
            match tok.trim() {
                "ignorespace" => cfg.ignore_space = true,
                "ignoredups" => cfg.ignore_dups = true,
                "ignoreboth" => {
                    cfg.ignore_space = true;
                    cfg.ignore_dups = true;
                }
                "erasedups" => cfg.erase_dups = true,
                _ => {}
            }
        }
        cfg
    }
}

/// Ensures `state.history` is initialized lazily from `$HISTFILE` / `~/.zsh_history`.
pub fn ensure_history(state: &mut ShellState) -> &mut History {
    if state.history.is_none() {
        let path = History::default_path(state);
        let mut hist = History::with_path(path.clone());
        let _ = hist.load_from_file(&path);
        state.history = Some(hist);
    }
    state.history.as_mut().expect("history initialized")
}

/// Builtin `history` supporting `[N]`, `-c`, `-d offset`, `-a`, `-r`, `-w`, `-s`, `-p`.
pub fn cmd_history(args: &[String], state: &mut ShellState) -> ExecFlow {
    let default_path = History::default_path(state);
    let histcontrol = state.get_var_str("HISTCONTROL");

    if args.is_empty() {
        let hist = ensure_history(state);
        print_history(hist, hist.len());
        return ExecFlow::Normal(0);
    }

    match args[0].as_str() {
        "-c" => {
            let hist = ensure_history(state);
            hist.clear();
            ExecFlow::Normal(0)
        }
        "-d" => {
            let Some(spec) = args.get(1) else {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: history: -d: option requires an argument"
                );
                return ExecFlow::Normal(2);
            };
            let hist = ensure_history(state);
            if delete_by_spec(hist, spec) {
                ExecFlow::Normal(0)
            } else {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: history: {spec}: history position out of range"
                );
                ExecFlow::Normal(1)
            }
        }
        "-a" => {
            let target = args.get(1).map(PathBuf::from).unwrap_or(default_path);
            let hist = ensure_history(state);
            match hist.append_unsaved_to_file(&target) {
                Ok(_) => ExecFlow::Normal(0),
                Err(e) => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "orsh: history: {}: {e}",
                        target.display()
                    );
                    ExecFlow::Normal(1)
                }
            }
        }
        "-r" | "-n" => {
            let target = args.get(1).map(PathBuf::from).unwrap_or(default_path);
            let hist = ensure_history(state);
            match hist.append_from_file(&target) {
                Ok(_) => ExecFlow::Normal(0),
                Err(e) => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "orsh: history: {}: {e}",
                        target.display()
                    );
                    ExecFlow::Normal(1)
                }
            }
        }
        "-w" => {
            let target = args.get(1).map(PathBuf::from).unwrap_or(default_path);
            let hist = ensure_history(state);
            match hist.save_to_file(&target) {
                Ok(_) => {
                    hist.mark_saved();
                    ExecFlow::Normal(0)
                }
                Err(e) => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "orsh: history: {}: {e}",
                        target.display()
                    );
                    ExecFlow::Normal(1)
                }
            }
        }
        "-s" => {
            if args.len() > 1 {
                let line = args[1..].join(" ");
                let ts = History::now_unix_secs();
                let hist = ensure_history(state);
                let prev_inc = hist.config.inc_append;
                hist.config.inc_append = false;
                hist.push_with_control(&line, ts, 0, histcontrol.as_deref());
                hist.config.inc_append = prev_inc;
            }
            ExecFlow::Normal(0)
        }
        "-p" => {
            let mut out = std::io::stdout().lock();
            for item in &args[1..] {
                let _ = writeln!(out, "{item}");
            }
            ExecFlow::Normal(0)
        }
        other => {
            let hist = ensure_history(state);
            let trimmed = other.trim_start_matches('-');
            if let Ok(n) = trimmed.parse::<usize>() {
                print_history(hist, n);
                ExecFlow::Normal(0)
            } else {
                let _ = writeln!(std::io::stderr(), "orsh: history: {other}: invalid option");
                ExecFlow::Normal(2)
            }
        }
    }
}

fn print_history(hist: &History, count: usize) {
    let total = hist.len();
    let start = total.saturating_sub(count);
    let mut out = std::io::stdout().lock();
    for idx in start..total {
        if let Some(cmd) = hist.get(idx) {
            let _ = writeln!(out, "{:>5}  {}", idx + 1, cmd);
        }
    }
}

fn delete_by_spec(hist: &mut History, spec: &str) -> bool {
    // Support `start-end` range (e.g. `2-4`) when hyphen is not leading negative sign.
    if let Some((a, b)) = spec.split_once('-') {
        if !a.is_empty() && !b.is_empty() {
            if let (Ok(s), Ok(e)) = (a.parse::<isize>(), b.parse::<isize>()) {
                let Some(si) = resolve_offset(hist.len(), s) else {
                    return false;
                };
                let Some(ei) = resolve_offset(hist.len(), e) else {
                    return false;
                };
                if si <= ei {
                    return hist.delete_range(si, ei);
                }
                return false;
            }
        }
    }
    let Ok(off) = spec.parse::<isize>() else {
        return false;
    };
    let Some(idx) = resolve_offset(hist.len(), off) else {
        return false;
    };
    hist.delete_entry(idx)
}

fn resolve_offset(len: usize, off: isize) -> Option<usize> {
    if len == 0 || off == 0 {
        return None;
    }
    if off > 0 {
        let idx = (off as usize) - 1;
        (idx < len).then_some(idx)
    } else {
        let back = (-off) as usize;
        (back <= len).then(|| len - back)
    }
}
