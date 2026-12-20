//! Compact, low-memory `.zsh_history` store with incremental append, deduplication,
//! prefix search, and sub-millisecond autosuggestions.

pub mod suggest;
pub mod zsh_fmt;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::exec::ExecFlow;
use crate::state::ShellState;

/// Compact index handle into `History::arena`.
/// Keeps per-entry heap overhead to 24 bytes with zero per-entry `String` allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryEntry {
    pub start: u32,
    pub len: u32,
    pub timestamp: u64,
    pub elapsed: u32,
}

/// Configuration flags aligned with Zsh history options.
#[derive(Debug, Clone, Copy)]
pub struct HistoryConfig {
    pub max_entries: usize,
    pub ignore_dups: bool,
    pub ignore_space: bool,
    pub inc_append: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            max_entries: 50_000,
            ignore_dups: true,
            ignore_space: true,
            inc_append: true,
        }
    }
}

/// Contiguous-arena command history store compatible with `~/.zsh_history`.
#[derive(Debug, Clone)]
pub struct History {
    arena: String,
    entries: Vec<HistoryEntry>,
    pub path: Option<PathBuf>,
    pub config: HistoryConfig,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self {
            arena: String::new(),
            entries: Vec::new(),
            path: None,
            config: HistoryConfig::default(),
        }
    }

    pub fn with_path(path: PathBuf) -> Self {
        let mut h = Self::new();
        h.path = Some(path);
        h
    }

    /// Resolves the default history path from `$HISTFILE` or `$HOME/.zsh_history`.
    pub fn default_path(state: &ShellState) -> PathBuf {
        if let Some(p) = state.get_var_str("HISTFILE") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        let home = state
            .get_var_str("HOME")
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_else(|| ".".to_owned());
        PathBuf::from(home).join(".zsh_history")
    }

    /// Loads history from raw bytes into the contiguous arena.
    pub fn load_from_bytes(&mut self, raw: &[u8]) {
        self.arena.clear();
        self.entries.clear();
        // Extended history headers occupy ~50% of bytes; reserve exact estimate to minimize RssAnon.
        self.arena.reserve(raw.len() / 2);
        self.entries.reserve((raw.len() / 30).max(64));

        zsh_fmt::parse_zsh_history_streaming(raw, |timestamp, elapsed, cmd| {
            let start = self.arena.len();
            if start + cmd.len() > u32::MAX as usize {
                return;
            }
            self.arena.push_str(cmd);
            self.entries.push(HistoryEntry {
                start: start as u32,
                len: cmd.len() as u32,
                timestamp,
                elapsed,
            });
        });

        if self.entries.len() > self.config.max_entries {
            let drop_count = self.entries.len() - self.config.max_entries;
            self.entries.drain(0..drop_count);
        }
    }

    /// Reads and parses `path` if it exists; silently starts empty if missing.
    pub fn load_from_file(&mut self, path: &Path) -> std::io::Result<usize> {
        self.path = Some(path.to_path_buf());
        match fs::read(path) {
            Ok(bytes) => {
                self.load_from_bytes(&bytes);
                Ok(self.entries.len())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn arena_bytes(&self) -> usize {
        self.arena.len()
    }

    /// Returns command text at 0-based index `idx`.
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&str> {
        let e = self.entries.get(idx)?;
        let s = e.start as usize;
        let end = s + e.len as usize;
        self.arena.get(s..end)
    }

    #[inline]
    pub fn entry(&self, idx: usize) -> Option<HistoryEntry> {
        self.entries.get(idx).copied()
    }

    /// Returns current Unix timestamp in seconds.
    pub fn now_unix_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Pushes a command into memory (respecting `ignore_space` and `ignore_dups`)
    /// and optionally incrementally appends it to `self.path`.
    pub fn push(&mut self, cmd: &str, timestamp: u64, elapsed: u32) -> bool {
        let trimmed_end = cmd.trim_end_matches(['\r', '\n']);
        if trimmed_end.trim().is_empty() {
            return false;
        }
        if self.config.ignore_space && trimmed_end.starts_with(' ') {
            return false;
        }
        if self.config.ignore_dups {
            if let Some(last) = self.entries.last().and_then(|e| {
                let s = e.start as usize;
                self.arena.get(s..s + e.len as usize)
            }) {
                if last == trimmed_end {
                    return false;
                }
            }
        }
        let start = self.arena.len();
        if start + trimmed_end.len() > u32::MAX as usize {
            return false;
        }
        let ts = if timestamp == 0 {
            Self::now_unix_secs()
        } else {
            timestamp
        };
        self.arena.push_str(trimmed_end);
        self.entries.push(HistoryEntry {
            start: start as u32,
            len: trimmed_end.len() as u32,
            timestamp: ts,
            elapsed,
        });
        if self.entries.len() > self.config.max_entries {
            self.entries.remove(0);
        }
        if self.config.inc_append {
            if let Some(p) = self.path.clone() {
                let _ = self.append_record_to_file(&p, trimmed_end, ts, elapsed);
            }
        }
        true
    }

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
        let encoded = zsh_fmt::format_extended_record(cmd, timestamp, elapsed);
        f.write_all(&encoded)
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

    /// Searches backward from `before_idx` (exclusive; `None` starts from newest)
    /// for the first entry starting with `prefix`.
    pub fn search_prefix_prev(
        &self,
        prefix: &str,
        before_idx: Option<usize>,
    ) -> Option<(usize, &str)> {
        let mut idx = before_idx.unwrap_or(self.entries.len());
        let pbytes = prefix.as_bytes();
        while idx > 0 {
            idx -= 1;
            let e = self.entries[idx];
            let cmd = &self.arena[e.start as usize..(e.start + e.len) as usize];
            if cmd.as_bytes().starts_with(pbytes) {
                return Some((idx, cmd));
            }
        }
        None
    }

    /// Searches forward from `after_idx` (exclusive) for the next entry starting with `prefix`.
    pub fn search_prefix_next(&self, prefix: &str, after_idx: usize) -> Option<(usize, &str)> {
        let pbytes = prefix.as_bytes();
        let mut idx = after_idx.saturating_add(1);
        while idx < self.entries.len() {
            let e = self.entries[idx];
            let cmd = &self.arena[e.start as usize..(e.start + e.len) as usize];
            if cmd.as_bytes().starts_with(pbytes) {
                return Some((idx, cmd));
            }
            idx += 1;
        }
        None
    }

    /// Returns unique commands in most-recent-first order (ideal for `fzf` `Ctrl+R`).
    pub fn unique_recent(&self) -> Vec<&str> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(self.entries.len().min(4096));
        let mut out = Vec::with_capacity(self.entries.len().min(4096));
        for e in self.entries.iter().rev() {
            let cmd = &self.arena[e.start as usize..(e.start + e.len) as usize];
            if seen.insert(cmd) {
                out.push(cmd);
            }
        }
        out
    }

    /// Inline ghost autosuggestion for `prefix`.
    #[inline]
    pub fn suggest(&self, prefix: &str) -> Option<&str> {
        suggest::suggest_from_history(self, prefix)
    }
}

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

/// Builtin `history [N]` implementation reading `$HISTFILE` / `~/.zsh_history`.
pub fn cmd_history(args: &[String], state: &ShellState) -> ExecFlow {
    let mut hist = History::new();
    let path = History::default_path(state);
    let _ = hist.load_from_file(&path);

    let count: usize = args
        .iter()
        .find_map(|a| {
            let trimmed = a.trim_start_matches('-');
            trimmed.parse::<usize>().ok()
        })
        .unwrap_or(hist.len());

    let total = hist.len();
    let start = total.saturating_sub(count);
    let mut out = std::io::stdout().lock();
    for idx in start..total {
        if let Some(cmd) = hist.get(idx) {
            let _ = writeln!(out, "{:>5}  {}", idx + 1, cmd);
        }
    }
    ExecFlow::Normal(0)
}
