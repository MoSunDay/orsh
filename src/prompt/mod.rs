//! Native zero-fork Zsh prompt & theme engine combining `%` escape rendering,
//! `.git/index` binary inspection, and built-in/OMZ themes.

pub mod bash_ps1;
pub mod colors;
pub mod escape;
pub mod git;
pub mod git_index;
pub mod gitignore;
pub mod themes;
pub mod themes_extra;
pub mod zsh_theme_loader;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_git;

use std::path::{Path, PathBuf};

use crate::jobs::JobTable;
use crate::prompt::bash_ps1::render_bash_ps1;
use crate::prompt::escape::{render_zsh_prompt, PromptContext};
use crate::prompt::git::inspect_vcs;
use crate::prompt::git_index::GitStatusCache;
use crate::prompt::themes::{render_theme, RenderedPrompt};
use crate::state::ShellState;
use crate::sys;

/// Stateful prompt renderer holding a lightweight `(repo, mtime)` Git cache.
#[derive(Debug, Default, Clone)]
pub struct PromptEngine {
    pub git_cache: GitStatusCache,
}

impl PromptEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a `PromptContext` from live `ShellState`, active `JobTable`, and history index.
    pub fn build_context(
        &mut self,
        state: &ShellState,
        jobs: &JobTable,
        history_num: usize,
    ) -> PromptContext {
        let cwd = state
            .get_var_str("PWD")
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| ".".to_owned());
        let home = state
            .get_var_str("HOME")
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        let user = state
            .get_var_str("USER")
            .or_else(|| std::env::var("USER").ok())
            .unwrap_or_else(sys::current_username);
        let hostname = state
            .get_var_str("HOSTNAME")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(sys::current_hostname);
        let shlvl = state
            .get_var_str("SHLVL")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1);
        let virtualenv = state.get_var_str("VIRTUAL_ENV").filter(|s| !s.is_empty());
        let check_dirty = state
            .get_var_str("DISABLE_UNTRACKED_FILES_DIRTY")
            .as_deref()
            != Some("true");
        let vcs = inspect_vcs(Path::new(&cwd), &mut self.git_cache, check_dirty);

        PromptContext {
            user,
            hostname,
            cwd,
            home,
            last_status: state.last_status,
            is_root: unsafe { libc::geteuid() == 0 },
            job_count: jobs.active_count(),
            shlvl,
            history_num,
            virtualenv,
            vcs,
            fixed_time: None,
        }
    }

    /// Renders `(left_prompt, right_prompt)` using `$ORSH_CUSTOM_PROMPT` / `$PROMPT`
    /// if explicitly overridden, otherwise rendering the active `$ZSH_THEME` (default `ys`).
    pub fn render(
        &mut self,
        state: &ShellState,
        jobs: &JobTable,
        history_num: usize,
    ) -> RenderedPrompt {
        let ctx = self.build_context(state, jobs, history_num);

        // Explicit custom `$PROMPT` takes precedence only when no theme is forcing override
        if let Some(custom) = state.get_var_str("ORSH_PROMPT").filter(|s| !s.is_empty()) {
            let rprompt = state
                .get_var_str("RPROMPT")
                .map(|r| render_zsh_prompt(&r, &ctx))
                .unwrap_or_default();
            return RenderedPrompt {
                left: render_zsh_prompt(&custom, &ctx),
                right: rprompt,
            };
        }

        let explicit_theme = if !state.zsh_theme.is_empty() {
            Some(state.zsh_theme.clone())
        } else {
            state.get_var_str("ZSH_THEME").filter(|s| !s.is_empty())
        };

        // Native Bash `$PS1` protocol when no Zsh theme is selected and `$PS1` is configured.
        if explicit_theme.is_none() {
            if let Some(ps1) = state.get_var_str("PS1").filter(|s| !s.is_empty()) {
                let rprompt = state
                    .get_var_str("RPROMPT")
                    .map(|r| render_zsh_prompt(&r, &ctx))
                    .unwrap_or_default();
                return RenderedPrompt {
                    left: render_bash_ps1(&ps1, &ctx),
                    right: rprompt,
                };
            }
        }

        let theme = explicit_theme.unwrap_or_else(|| "ys".to_owned());

        let zsh_dir = state
            .get_var_str("ZSH")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let h = &ctx.home;
                if h.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(h).join(".oh-my-zsh"))
                }
            });

        let mut rendered = render_theme(&theme, &ctx, zsh_dir.as_deref());
        if rendered.right.is_empty() {
            if let Some(r) = state.get_var_str("RPROMPT").filter(|s| !s.is_empty()) {
                rendered.right = render_zsh_prompt(&r, &ctx);
            }
        }
        rendered
    }
}
