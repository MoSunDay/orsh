//! Compact, low-memory `.zsh_history` store with incremental append, deduplication,
//! prefix search, and sub-millisecond autosuggestions.

pub mod builtin;
pub mod suggest;
pub mod zsh_fmt;

#[cfg(test)]
mod tests;

pub use builtin::{cmd_history, HistControl, HistoryNav};

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
    saved_len: usize,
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
            saved_len: 0,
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
        self.saved_len = self.entries.len();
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

    /// Pushes a command into memory (respecting `self.config` flags)
    /// and optionally incrementally appends it to `self.path`.
    pub fn push(&mut self, cmd: &str, timestamp: u64, elapsed: u32) -> bool {
        self.push_inner(
            cmd,
            timestamp,
            elapsed,
            HistControl {
                ignore_space: self.config.ignore_space,
                ignore_dups: self.config.ignore_dups,
                erase_dups: false,
            },
        )
    }

    /// Pushes a command honoring Bash `$HISTCONTROL` (`ignorespace`, `ignoredups`, `ignoreboth`, `erasedups`).
    pub fn push_with_control(
        &mut self,
        cmd: &str,
        timestamp: u64,
        elapsed: u32,
        histcontrol: Option<&str>,
    ) -> bool {
        let ctrl = if histcontrol.is_some() {
            HistControl::parse(histcontrol)
        } else {
            HistControl {
                ignore_space: self.config.ignore_space,
                ignore_dups: self.config.ignore_dups,
                erase_dups: false,
            }
        };
        self.push_inner(cmd, timestamp, elapsed, ctrl)
    }

    fn push_inner(&mut self, cmd: &str, timestamp: u64, elapsed: u32, ctrl: HistControl) -> bool {
        let trimmed_end = cmd.trim_end_matches(['\r', '\n']);
        if trimmed_end.trim().is_empty() {
            return false;
        }
        if ctrl.ignore_space && trimmed_end.starts_with(' ') {
            return false;
        }
        if ctrl.erase_dups {
            let arena = &self.arena;
            let mut removed_before_saved = 0usize;
            let saved = self.saved_len;
            let mut idx = 0usize;
            self.entries.retain(|e| {
                let s = e.start as usize;
                let keep = arena.get(s..s + e.len as usize) != Some(trimmed_end);
                if !keep && idx < saved {
                    removed_before_saved += 1;
                }
                idx += 1;
                keep
            });
            self.saved_len = self.saved_len.saturating_sub(removed_before_saved);
        } else if ctrl.ignore_dups {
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
            self.saved_len = self.saved_len.saturating_sub(1);
        }
        if self.config.inc_append {
            if let Some(p) = self.path.clone() {
                if self
                    .append_record_to_file(&p, trimmed_end, ts, elapsed)
                    .is_ok()
                {
                    self.saved_len = self.entries.len();
                }
            }
        }
        true
    }

    /// Clears all in-memory history entries (`history -c`).
    pub fn clear(&mut self) {
        self.arena.clear();
        self.entries.clear();
        self.saved_len = 0;
    }

    /// Deletes a single 0-based history entry (`history -d`).
    pub fn delete_entry(&mut self, idx: usize) -> bool {
        if idx >= self.entries.len() {
            return false;
        }
        self.entries.remove(idx);
        if idx < self.saved_len {
            self.saved_len = self.saved_len.saturating_sub(1);
        }
        true
    }

    /// Deletes an inclusive 0-based entry range (`history -d start-end`).
    pub fn delete_range(&mut self, start: usize, end: usize) -> bool {
        if start > end || end >= self.entries.len() {
            return false;
        }
        let count_before_saved = (start..=end).filter(|&i| i < self.saved_len).count();
        self.entries.drain(start..=end);
        self.saved_len = self.saved_len.saturating_sub(count_before_saved);
        true
    }

    /// Marks all current entries as saved (used after `history -w`).
    pub fn mark_saved(&mut self) {
        self.saved_len = self.entries.len();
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
