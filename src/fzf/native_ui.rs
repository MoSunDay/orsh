//! Pure-Rust zero-fork inline interactive `fzf` TUI over raw POSIX termios.
//!
//! Renders a compact reverse-layout picker directly below the active prompt line
//! without alt-screen flicker, highlights matched characters, supports multi-select
//! (`Tab`) and full Emacs query editing, and restores the screen cleanly on exit.

use std::collections::BTreeSet;

use crate::fzf::fuzzy::{filter_and_rank, RankedMatch};
use crate::fzf::FzfResult;
use crate::line_editor::term::{read_key_event, KeyEvent};
use crate::sys::fd::write_all_fd;
use crate::sys::tty::{enable_raw_mode, set_termios, terminal_size};

/// Configuration for the built-in pure-Rust inline fuzzy picker.
#[derive(Debug, Clone)]
pub struct NativeFzfConfig {
    pub prompt: String,
    pub initial_query: String,
    pub multi: bool,
    pub max_height: usize,
    pub preserve_order_tiebreak: bool,
}

impl Default for NativeFzfConfig {
    fn default() -> Self {
        Self {
            prompt: "> ".to_owned(),
            initial_query: String::new(),
            multi: false,
            max_height: 12,
            preserve_order_tiebreak: false,
        }
    }
}

/// Pure-data state for the inline picker (unit-testable without a PTY).
#[derive(Debug, Clone)]
pub struct NativeFzfState {
    pub query: String,
    pub cursor: usize,
    pub matches: Vec<RankedMatch>,
    pub selected: usize,
    pub scroll: usize,
    pub marked: BTreeSet<usize>,
}

impl NativeFzfState {
    pub fn new(candidates: &[String], cfg: &NativeFzfConfig) -> Self {
        let query = cfg.initial_query.clone();
        let cursor = query.len();
        let matches = filter_and_rank(candidates, &query, cfg.preserve_order_tiebreak);
        Self {
            query,
            cursor,
            matches,
            selected: 0,
            scroll: 0,
            marked: BTreeSet::new(),
        }
    }

    fn refilter(&mut self, candidates: &[String], cfg: &NativeFzfConfig) {
        self.matches = filter_and_rank(candidates, &self.query, cfg.preserve_order_tiebreak);
        self.selected = 0;
        self.scroll = 0;
    }

    fn move_selection(&mut self, delta: isize, list_rows: usize) {
        if self.matches.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let max_idx = self.matches.len() - 1;
        let next = (self.selected as isize + delta).clamp(0, max_idx as isize) as usize;
        self.selected = next;
        let rows = list_rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
    }

    fn prev_char_boundary(&self) -> usize {
        if self.cursor == 0 {
            return 0;
        }
        self.query[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self) -> usize {
        if self.cursor >= self.query.len() {
            return self.query.len();
        }
        let ch = self.query[self.cursor..].chars().next().unwrap();
        self.cursor + ch.len_utf8()
    }

    /// Processes a single `KeyEvent`, returning `Some(FzfResult)` when the picker finishes.
    pub fn apply_key(
        &mut self,
        ev: KeyEvent,
        candidates: &[String],
        cfg: &NativeFzfConfig,
        list_rows: usize,
    ) -> Option<FzfResult> {
        match ev {
            KeyEvent::Enter => {
                if cfg.multi && !self.marked.is_empty() {
                    let chosen: Vec<String> = self
                        .marked
                        .iter()
                        .filter_map(|&idx| candidates.get(idx).cloned())
                        .collect();
                    return Some(if chosen.is_empty() {
                        FzfResult::Cancelled
                    } else {
                        FzfResult::Selected(chosen)
                    });
                }
                if let Some(m) = self.matches.get(self.selected) {
                    if let Some(val) = candidates.get(m.index) {
                        return Some(FzfResult::Selected(vec![val.clone()]));
                    }
                }
                Some(FzfResult::Cancelled)
            }
            KeyEvent::Esc | KeyEvent::Ctrl('c') | KeyEvent::Ctrl('g') | KeyEvent::Eof => {
                Some(FzfResult::Cancelled)
            }
            KeyEvent::Down | KeyEvent::Ctrl('n') | KeyEvent::Ctrl('j') => {
                self.move_selection(1, list_rows);
                None
            }
            KeyEvent::Up | KeyEvent::Ctrl('p') | KeyEvent::Ctrl('k') => {
                self.move_selection(-1, list_rows);
                None
            }
            KeyEvent::Tab | KeyEvent::BackTab => {
                if cfg.multi {
                    if let Some(m) = self.matches.get(self.selected) {
                        if !self.marked.remove(&m.index) {
                            self.marked.insert(m.index);
                        }
                    }
                }
                let delta = if matches!(ev, KeyEvent::Tab) { 1 } else { -1 };
                self.move_selection(delta, list_rows);
                None
            }
            KeyEvent::Left | KeyEvent::Ctrl('b') => {
                self.cursor = self.prev_char_boundary();
                None
            }
            KeyEvent::Right | KeyEvent::Ctrl('f') => {
                self.cursor = self.next_char_boundary();
                None
            }
            KeyEvent::Home | KeyEvent::Ctrl('a') => {
                self.cursor = 0;
                None
            }
            KeyEvent::End | KeyEvent::Ctrl('e') => {
                self.cursor = self.query.len();
                None
            }
            KeyEvent::Backspace => {
                if self.cursor > 0 {
                    let prev = self.prev_char_boundary();
                    self.query.drain(prev..self.cursor);
                    self.cursor = prev;
                    self.refilter(candidates, cfg);
                }
                None
            }
            KeyEvent::Delete => {
                if self.cursor < self.query.len() {
                    let next = self.next_char_boundary();
                    self.query.drain(self.cursor..next);
                    self.refilter(candidates, cfg);
                }
                None
            }
            KeyEvent::Ctrl('u') => {
                if self.cursor > 0 {
                    self.query.drain(..self.cursor);
                    self.cursor = 0;
                    self.refilter(candidates, cfg);
                }
                None
            }
            KeyEvent::Ctrl('w') | KeyEvent::Alt('\x7f') => {
                if self.cursor > 0 {
                    let bytes = self.query.as_bytes();
                    let mut p = self.cursor;
                    while p > 0 && bytes[p - 1].is_ascii_whitespace() {
                        p -= 1;
                    }
                    while p > 0 && !bytes[p - 1].is_ascii_whitespace() {
                        p -= 1;
                    }
                    self.query.drain(p..self.cursor);
                    self.cursor = p;
                    self.refilter(candidates, cfg);
                }
                None
            }
            KeyEvent::Char(c) if !c.is_control() => {
                self.query.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                self.refilter(candidates, cfg);
                None
            }
            KeyEvent::Paste(s) => {
                let clean: String = s
                    .chars()
                    .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                    .collect();
                self.query.insert_str(self.cursor, &clean);
                self.cursor += clean.len();
                self.refilter(candidates, cfg);
                None
            }
            _ => None,
        }
    }
}

/// Renders one complete ANSI frame starting at Row 0 and returns the cursor back to Row 0.
pub fn render_native_frame(
    state: &NativeFzfState,
    candidates: &[String],
    cfg: &NativeFzfConfig,
    cols: usize,
    list_rows: usize,
) -> String {
    let width = cols.max(20);
    let mut out = String::with_capacity(width * (list_rows + 3));

    // Row 0: prompt + query
    let max_query_chars = width.saturating_sub(cfg.prompt.chars().count() + 1);
    let visible_query = truncate_chars(&state.query, max_query_chars);
    out.push_str("\r\x1b[2K\x1b[1;36m");
    out.push_str(&cfg.prompt);
    out.push_str("\x1b[0m");
    out.push_str(&visible_query);

    // Row 1: matched/total counter + subtle divider
    let marked_tag = if cfg.multi && !state.marked.is_empty() {
        format!(" ({})", state.marked.len())
    } else {
        String::new()
    };
    let info = format!("  {}/{}{marked_tag}", state.matches.len(), candidates.len());
    let rule_len = width.saturating_sub(info.len() + 2).min(48);
    out.push_str("\r\n\x1b[2K\x1b[33m");
    out.push_str(&info);
    out.push_str("\x1b[0m \x1b[2m");
    for _ in 0..rule_len {
        out.push('─');
    }
    out.push_str("\x1b[0m");

    // Rows 2..2+visible: candidate rows
    let end = (state.scroll + list_rows).min(state.matches.len());
    let visible_slice = if state.scroll < end {
        &state.matches[state.scroll..end]
    } else {
        &[]
    };

    for (offset, m) in visible_slice.iter().enumerate() {
        let row_idx = state.scroll + offset;
        let is_sel = row_idx == state.selected;
        let is_marked = state.marked.contains(&m.index);
        out.push_str("\r\n\x1b[2K");
        if is_sel {
            out.push_str("\x1b[1;31m>\x1b[0m\x1b[48;5;237m");
        } else {
            out.push(' ');
        }
        out.push(if is_marked { '*' } else { ' ' });
        let text = &candidates[m.index];
        render_highlighted_candidate(
            &mut out,
            text,
            &m.positions,
            width.saturating_sub(3),
            is_sel,
        );
        out.push_str("\x1b[0m");
    }

    // Clear any stale rows below the current candidate list.
    out.push_str("\x1b[J");

    // Move cursor back up to Row 0 and place it at the active query cursor column.
    let rows_below = 1 + visible_slice.len();
    out.push_str(&format!("\x1b[{rows_below}A\r"));
    let cursor_chars = state.query[..state.cursor].chars().count();
    let cursor_col = (cfg.prompt.chars().count() + cursor_chars).min(width.saturating_sub(1));
    if cursor_col > 0 {
        out.push_str(&format!("\x1b[{cursor_col}C"));
    }
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn render_highlighted_candidate(
    out: &mut String,
    text: &str,
    positions: &[usize],
    max_cols: usize,
    is_sel: bool,
) {
    let mut pos_iter = positions.iter().copied().peekable();
    let mut hl_active = false;

    for (char_idx, ch) in text.chars().take(max_cols).enumerate() {
        while pos_iter.peek().is_some_and(|&p| p < char_idx) {
            pos_iter.next();
        }
        let is_hit = pos_iter.peek() == Some(&char_idx);
        if is_hit && !hl_active {
            out.push_str("\x1b[1;32m");
            hl_active = true;
        } else if !is_hit && hl_active {
            out.push_str(if is_sel {
                "\x1b[0m\x1b[48;5;237m"
            } else {
                "\x1b[0m"
            });
            hl_active = false;
        }
        let disp = match ch {
            '\n' => '↵',
            '\r' | '\t' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        out.push(disp);
    }
}

/// Runs the interactive pure-Rust zero-fork fuzzy picker directly on stdin/stdout TTY.
pub fn run_native_fzf(candidates: &[String], cfg: &NativeFzfConfig) -> FzfResult {
    if candidates.is_empty() {
        return FzfResult::Cancelled;
    }
    let is_tty = unsafe { libc::isatty(0) != 0 && libc::isatty(1) != 0 };
    if !is_tty {
        return FzfResult::Cancelled;
    }
    let Ok(orig_term) = enable_raw_mode(0) else {
        return FzfResult::Cancelled;
    };

    // Move one line below the shell prompt so the prompt stays visible above the picker.
    let _ = write_all_fd(1, b"\r\n");

    let mut state = NativeFzfState::new(candidates, cfg);
    let mut pending: Vec<u8> = Vec::with_capacity(32);

    let result = loop {
        let (cols, rows) = terminal_size(1);
        let max_rows = (rows as usize).saturating_sub(4).max(3);
        let list_rows = cfg.max_height.min(max_rows).max(1);

        let frame = render_native_frame(&state, candidates, cfg, cols as usize, list_rows);
        let _ = write_all_fd(1, frame.as_bytes());

        let ev = match read_key_event(0, &mut pending) {
            Ok(e) => e,
            Err(_) => break FzfResult::Cancelled,
        };
        if let Some(done) = state.apply_key(ev, candidates, cfg, list_rows) {
            break done;
        }
    };

    // Erase the inline picker cleanly and return cursor to the shell prompt line.
    let _ = write_all_fd(1, b"\r\x1b[J\x1b[1A\r");
    let _ = set_termios(0, &orig_term);
    result
}
