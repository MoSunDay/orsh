//! Interactive colored multi-column completion grid menu and LCP calculator.

use crate::complete::providers::Candidate;
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::term::KeyEvent;
use crate::line_editor::wcwidth::visible_width_ansi as visible_width;

/// Outcome of sending a key event to the active completion menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuNavOutcome {
    Updated,
    Accepted,
    Cancelled,
    PassThrough,
}

/// Interactive grid menu state rendered below the edit line.
#[derive(Debug, Default, Clone)]
pub struct CompletionMenu {
    pub active: bool,
    pub replace_start: usize,
    pub replace_end: usize,
    pub original_token: String,
    pub candidates: Vec<Candidate>,
    pub selected: usize,
    pub num_cols: usize,
}

impl CompletionMenu {
    pub fn clear(&mut self) {
        self.active = false;
        self.candidates.clear();
        self.selected = 0;
        self.num_cols = 1;
    }

    /// Opens the menu with `candidates` and immediately inserts the first selection.
    pub fn open(
        &mut self,
        replace_start: usize,
        replace_end: usize,
        original_token: String,
        candidates: Vec<Candidate>,
        reverse: bool,
    ) {
        self.active = !candidates.is_empty();
        self.replace_start = replace_start;
        self.replace_end = replace_end;
        self.original_token = original_token;
        self.selected = if reverse && !candidates.is_empty() {
            candidates.len() - 1
        } else {
            0
        };
        self.candidates = candidates;
        self.num_cols = 1;
    }

    /// Applies the currently highlighted candidate into `buf`, tracking the updated range.
    pub fn apply_selected(&mut self, buf: &mut EditBuffer, include_trailing_space: bool) {
        let Some(cand) = self.candidates.get(self.selected) else {
            return;
        };
        let mut repl = cand.value.clone();
        if include_trailing_space && cand.append_space {
            repl.push(' ');
        }
        buf.replace_range(self.replace_start, self.replace_end, &repl);
        self.replace_end = self.replace_start + repl.len();
    }

    /// Restores the original token before the menu was opened.
    pub fn restore_original(&mut self, buf: &mut EditBuffer) {
        buf.replace_range(self.replace_start, self.replace_end, &self.original_token);
        self.replace_end = self.replace_start + self.original_token.len();
    }

    /// Handles navigation keys (`Tab`, `Shift+Tab`, arrows, `Enter`, `Esc`).
    pub fn navigate(&mut self, buf: &mut EditBuffer, key: &KeyEvent) -> MenuNavOutcome {
        if !self.active || self.candidates.is_empty() {
            return MenuNavOutcome::PassThrough;
        }
        let len = self.candidates.len();
        let cols = self.num_cols.max(1);
        match key {
            KeyEvent::Tab | KeyEvent::Right => {
                self.selected = (self.selected + 1) % len;
                self.apply_selected(buf, false);
                MenuNavOutcome::Updated
            }
            KeyEvent::BackTab | KeyEvent::Left => {
                self.selected = if self.selected == 0 {
                    len - 1
                } else {
                    self.selected - 1
                };
                self.apply_selected(buf, false);
                MenuNavOutcome::Updated
            }
            KeyEvent::Down => {
                let next = self.selected + cols;
                self.selected = if next < len {
                    next
                } else {
                    self.selected % cols
                };
                self.apply_selected(buf, false);
                MenuNavOutcome::Updated
            }
            KeyEvent::Up => {
                if self.selected >= cols {
                    self.selected -= cols;
                } else {
                    let col = self.selected % cols;
                    let last_row_start = ((len - 1) / cols) * cols;
                    let candidate = last_row_start + col;
                    self.selected = if candidate < len {
                        candidate
                    } else {
                        candidate.saturating_sub(cols)
                    };
                }
                self.apply_selected(buf, false);
                MenuNavOutcome::Updated
            }
            KeyEvent::Enter => {
                self.apply_selected(buf, true);
                self.clear();
                MenuNavOutcome::Accepted
            }
            KeyEvent::Esc => {
                self.restore_original(buf);
                self.clear();
                MenuNavOutcome::Cancelled
            }
            _ => {
                self.clear();
                MenuNavOutcome::PassThrough
            }
        }
    }

    /// Renders a colored multi-column grid of candidates fitting within `term_cols` and `max_rows`.
    pub fn render_grid(&mut self, term_cols: usize, max_rows: usize) -> Vec<String> {
        if !self.active || self.candidates.is_empty() {
            return Vec::new();
        }
        let width_budget = term_cols.max(20);
        let max_item_w = self
            .candidates
            .iter()
            .map(|c| visible_width(&c.display))
            .max()
            .unwrap_or(8)
            .min(width_budget.saturating_sub(2));
        let col_w = (max_item_w + 2).max(4);
        let num_cols = (width_budget / col_w).max(1);
        self.num_cols = num_cols;

        let total_rows = self.candidates.len().div_ceil(num_cols);
        let visible_rows = total_rows.min(max_rows.max(1));
        let selected_row = self.selected / num_cols;
        let start_row = if selected_row >= visible_rows {
            selected_row + 1 - visible_rows
        } else {
            0
        };

        let mut lines = Vec::with_capacity(visible_rows + 1);
        for row in start_row..(start_row + visible_rows) {
            let mut line = String::with_capacity(width_budget + 32);
            for col in 0..num_cols {
                let idx = row * num_cols + col;
                let Some(cand) = self.candidates.get(idx) else {
                    break;
                };
                let is_sel = idx == self.selected;
                let vis = visible_width(&cand.display);
                if is_sel {
                    line.push_str("\x1b[7m");
                    line.push_str(&cand.display);
                    line.push_str("\x1b[0m");
                } else {
                    line.push_str(cand.kind.ansi_color());
                    line.push_str(&cand.display);
                    line.push_str("\x1b[0m");
                }
                if col + 1 < num_cols && col_w > vis {
                    for _ in 0..(col_w - vis) {
                        line.push(' ');
                    }
                }
            }
            lines.push(line);
        }

        if total_rows > visible_rows {
            lines.push(format!(
                "\x1b[38;5;242m  ({}/{}) Tab/Arrows: select  Enter: accept  Esc: cancel\x1b[0m",
                self.selected + 1,
                self.candidates.len()
            ));
        }
        lines
    }
}

/// Computes the longest common prefix across candidate `value` strings (UTF-8 char safe).
pub fn longest_common_prefix(cands: &[Candidate]) -> String {
    let Some(first) = cands.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.value.chars().collect();
    for c in &cands[1..] {
        let mut common = 0usize;
        for (a, b) in prefix.iter().zip(c.value.chars()) {
            if *a == b {
                common += 1;
            } else {
                break;
            }
        }
        prefix.truncate(common);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}
