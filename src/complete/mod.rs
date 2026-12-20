//! Smart context-aware Tab completion engine coordinating `PathExecCache`,
//! context providers, longest-common-prefix expansion, and interactive grid menus.

pub mod compgen;
pub mod git_comp;
pub mod menu;
pub mod path_cache;
pub mod progcomp;
pub mod providers;
pub mod tools;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;

use crate::complete::menu::{longest_common_prefix, CompletionMenu, MenuNavOutcome};
use crate::complete::path_cache::PathExecCache;
use crate::complete::providers::{
    generate_candidates, generate_candidates_mut, parse_token_context, Candidate,
};
use crate::jobs::JobTable;
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::term::KeyEvent;
use crate::line_editor::MenuAction;
use crate::state::ShellState;

const DEFAULT_MENU_MAX_ROWS: usize = 8;

/// Stateful Tab completion engine with lazy `$PATH` caching and interactive menu state.
#[derive(Debug, Default)]
pub struct CompletionEngine {
    pub path_cache: PathExecCache,
    pub menu: CompletionMenu,
}

impl CompletionEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_menu(&mut self) {
        self.menu.clear();
    }

    /// Generates candidates for `(line, cursor)` without mutating the buffer.
    pub fn complete_at(
        &mut self,
        line: &str,
        cursor: usize,
        state: &ShellState,
    ) -> (usize, usize, Vec<Candidate>) {
        let ctx = parse_token_context(line, cursor);
        let cands = generate_candidates(&ctx, state, &mut self.path_cache);
        (ctx.replace_start, ctx.replace_end, cands)
    }

    /// Generates candidates for `(line, cursor)` supporting `-F` completion functions.
    pub fn complete_at_mut(
        &mut self,
        line: &str,
        cursor: usize,
        state: &mut ShellState,
        jobs: &mut JobTable,
    ) -> (usize, usize, Vec<Candidate>) {
        let ctx = parse_token_context(line, cursor);
        let cands = generate_candidates_mut(&ctx, line, cursor, state, jobs, &mut self.path_cache);
        (ctx.replace_start, ctx.replace_end, cands)
    }

    /// Handles `Tab` / `Shift+Tab` on `buf` (read-only state, static programmable specs + builtins).
    pub fn on_tab(
        &mut self,
        buf: &mut EditBuffer,
        reverse: bool,
        state: &ShellState,
        term_cols: usize,
    ) -> MenuAction {
        let line = buf.text().to_owned();
        let cursor = buf.cursor();
        let (start, end, cands) = self.complete_at(&line, cursor, state);
        self.apply_tab_candidates(buf, &line, start, end, cands, reverse, term_cols)
    }

    /// Handles `Tab` / `Shift+Tab` with full mutable state (enabling `complete -F` functions).
    pub fn on_tab_mut(
        &mut self,
        buf: &mut EditBuffer,
        reverse: bool,
        state: &mut ShellState,
        jobs: &mut JobTable,
        term_cols: usize,
    ) -> MenuAction {
        let line = buf.text().to_owned();
        let cursor = buf.cursor();
        let (start, end, cands) = self.complete_at_mut(&line, cursor, state, jobs);
        self.apply_tab_candidates(buf, &line, start, end, cands, reverse, term_cols)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_tab_candidates(
        &mut self,
        buf: &mut EditBuffer,
        line: &str,
        start: usize,
        end: usize,
        cands: Vec<Candidate>,
        reverse: bool,
        term_cols: usize,
    ) -> MenuAction {
        if cands.is_empty() {
            self.menu.clear();
            return MenuAction::default();
        }
        if cands.len() == 1 {
            let only = &cands[0];
            let mut repl = only.value.clone();
            if only.append_space {
                repl.push(' ');
            }
            buf.replace_range(start, end, &repl);
            self.menu.clear();
            return MenuAction::default();
        }

        let original_token = line[start..end].to_owned();
        let lcp = longest_common_prefix(&cands);
        if lcp.len() > original_token.len() && lcp.starts_with(&original_token) {
            buf.replace_range(start, end, &lcp);
            let new_end = start + lcp.len();
            self.menu.open(start, new_end, lcp, cands, reverse);
        } else {
            self.menu.open(start, end, original_token, cands, reverse);
            self.menu.apply_selected(buf, false);
        }

        let menu_lines = self.menu.render_grid(term_cols, DEFAULT_MENU_MAX_ROWS);
        MenuAction {
            menu_lines,
            active: self.menu.active,
        }
    }

    /// Routes keys to the active completion menu (`Tab`/`Shift+Tab`/Arrows/`Enter`/`Esc`).
    pub fn on_menu_nav(
        &mut self,
        buf: &mut EditBuffer,
        key: &KeyEvent,
        term_cols: usize,
    ) -> Option<MenuAction> {
        if !self.menu.active {
            return None;
        }
        match self.menu.navigate(buf, key) {
            MenuNavOutcome::Updated => Some(MenuAction {
                menu_lines: self.menu.render_grid(term_cols, DEFAULT_MENU_MAX_ROWS),
                active: true,
            }),
            MenuNavOutcome::Accepted | MenuNavOutcome::Cancelled => Some(MenuAction::default()),
            MenuNavOutcome::PassThrough => None,
        }
    }

    /// Provides the top completion suffix for `SuggestStrategy::Completion` fallback.
    pub fn suggest_suffix(&mut self, prefix: &str, state: &ShellState) -> Option<String> {
        if prefix.trim().is_empty() {
            return None;
        }
        let (start, end, cands) = self.complete_at(prefix, prefix.len(), state);
        let token = &prefix[start..end];
        let first = cands.first()?;
        first
            .value
            .strip_prefix(token)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }
}
