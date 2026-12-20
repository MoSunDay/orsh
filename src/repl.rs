//! Full interactive REPL connecting PromptEngine, LineEditor, History, Autosuggestions,
//! FZF widgets, Smart Tab Completion, custom ZLE widgets (`Ctrl+G`), multiline continuation,
//! job notifications, and `precmd`/`preexec` hooks.

use std::io::Write;
use std::time::Instant;

use crate::complete::CompletionEngine;
use crate::exec::{eval_str_flow, ExecFlow};
use crate::fzf::trigger::run_trigger_completion;
use crate::fzf::widgets::{fzf_cd_widget, fzf_file_widget, fzf_history_widget};
use crate::history::suggest::{parse_strategies, suggest_with_strategies};
use crate::history::{History, HistoryNav};
use crate::jobs::JobTable;
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::term::KeyEvent;
use crate::line_editor::{read_line_interactive, EditorDelegate, EditorOutcome, MenuAction};
use crate::parser::{parse_str_with_aliases, ParseError};
use crate::prompt::PromptEngine;
use crate::state::var::VarValue;
use crate::state::ShellState;
use crate::sys::fd::write_all_fd;
use crate::sys::signal::install_interactive_signals;
use crate::sys::tty::terminal_size;

/// Live delegate bridging `LineEditor` with `History`, `CompletionEngine`, `fzf`, and ZLE widgets.
pub struct ReplDelegate<'a> {
    pub hist_nav: HistoryNav,
    pub completer: CompletionEngine,
    pub jobs: &'a mut JobTable,
    pub last_cmd: Option<String>,
}

impl<'a> ReplDelegate<'a> {
    pub fn new(jobs: &'a mut JobTable) -> Self {
        Self {
            hist_nav: HistoryNav::default(),
            completer: CompletionEngine::new(),
            jobs,
            last_cmd: None,
        }
    }
}

impl EditorDelegate for ReplDelegate<'_> {
    fn suggest(&mut self, buf: &str, state: &ShellState) -> Option<String> {
        let history = state.history.as_ref()?;
        let strat_var = state.get_var_str("ZSH_AUTOSUGGEST_STRATEGY");
        let strategies = parse_strategies(strat_var.as_deref());
        let completer = &mut self.completer;
        suggest_with_strategies(
            history,
            buf,
            self.last_cmd.as_deref(),
            &strategies,
            |prefix| completer.suggest_suffix(prefix, state),
        )
    }

    fn history_up(&mut self, current: &str, _prefix: &str, state: &ShellState) -> Option<String> {
        let history = state.history.as_ref()?;
        self.hist_nav.prev(history, current)
    }

    fn history_down(&mut self, _prefix: &str, state: &ShellState) -> Option<String> {
        let history = state.history.as_ref()?;
        self.hist_nav.next(history)
    }

    fn history_reset(&mut self) {
        self.hist_nav.reset();
    }

    fn on_tab(
        &mut self,
        buf: &mut EditBuffer,
        reverse: bool,
        state: &mut ShellState,
    ) -> MenuAction {
        if state.fzf_enabled && run_trigger_completion(buf, state) {
            self.completer.clear_menu();
            return MenuAction::default();
        }
        let (cols, _) = terminal_size(1);
        self.completer
            .on_tab_mut(buf, reverse, state, self.jobs, cols as usize)
    }

    fn on_menu_nav(&mut self, buf: &mut EditBuffer, key: &KeyEvent) -> Option<MenuAction> {
        let (cols, _) = terminal_size(1);
        self.completer.on_menu_nav(buf, key, cols as usize)
    }

    fn clear_menu(&mut self) {
        self.completer.clear_menu();
    }

    fn on_fzf_history(&mut self, buf: &mut EditBuffer, state: &mut ShellState) {
        if let Some(history) = state.history.clone() {
            let _ = fzf_history_widget(buf, &history, state);
        }
    }

    fn on_fzf_file(&mut self, buf: &mut EditBuffer, state: &mut ShellState) {
        let _ = fzf_file_widget(buf, state);
    }

    fn on_fzf_cd(&mut self, state: &mut ShellState) -> bool {
        fzf_cd_widget(state)
    }

    fn on_custom_widget(&mut self, widget: &str, buf: &mut EditBuffer, state: &mut ShellState) {
        let func_name = state
            .zle_widgets
            .get(widget)
            .cloned()
            .unwrap_or_else(|| widget.to_owned());
        if !state.functions.contains_key(&func_name) {
            return;
        }
        let _ = state.set_var("BUFFER", buf.text().to_owned());
        let _ = state.set_var("CURSOR", buf.cursor().to_string());
        let _ = eval_str_flow(&func_name, state, self.jobs);
        if let Some(new_buf) = state.get_var_str("BUFFER") {
            if new_buf != buf.text() {
                buf.set_text(new_buf);
            }
        }
    }
}

/// Runs the main interactive shell REPL loop until EOF or `exit`.
pub fn run_interactive_repl(state: &mut ShellState, jobs: &mut JobTable) -> i32 {
    install_interactive_signals();

    let hist_path = History::default_path(state);
    let mut history = History::with_path(hist_path.clone());
    let _ = history.load_from_file(&hist_path);
    state.history = Some(history);

    let mut prompt_engine = PromptEngine::new();
    let mut delegate = ReplDelegate::new(jobs);
    let mut pending_multiline = String::new();

    loop {
        // 1. Reap & announce finished background jobs before drawing a fresh prompt.
        if pending_multiline.is_empty() {
            for msg in delegate.jobs.take_notifications() {
                let _ = writeln!(std::io::stderr(), "{msg}");
            }
            run_prompt_hooks(state, delegate.jobs);
            update_terminal_title(state);
        }

        // 2. Render primary prompt (or `$PS2` continuation prompt).
        let hist_num = state.history.as_ref().map_or(0, History::len) + 1;
        let (left_prompt, right_prompt) = if pending_multiline.is_empty() {
            let rendered = prompt_engine.render(state, delegate.jobs, hist_num);
            let r = (!rendered.right.is_empty()).then_some(rendered.right);
            (rendered.left, r)
        } else {
            let ps2 = state
                .get_var_str("PS2")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "> ".to_owned());
            (ps2, None)
        };

        // 3. Read one line via raw-mode `LineEditor`.
        let outcome = match read_line_interactive(
            &left_prompt,
            right_prompt.as_deref(),
            state,
            &mut delegate,
        ) {
            Ok(o) => o,
            Err(_) => break,
        };

        match outcome {
            EditorOutcome::Eof => {
                if !pending_multiline.is_empty() {
                    pending_multiline.clear();
                    continue;
                }
                break;
            }
            EditorOutcome::Interrupted => {
                pending_multiline.clear();
                state.last_status = 130;
                continue;
            }
            EditorOutcome::RefreshPrompt => {
                prompt_engine.git_cache.clear();
                continue;
            }
            EditorOutcome::Line(line) => {
                if !pending_multiline.is_empty() {
                    pending_multiline.push('\n');
                }
                pending_multiline.push_str(&line);

                let candidate = pending_multiline.trim();
                if candidate.is_empty() {
                    pending_multiline.clear();
                    continue;
                }

                // Check for incomplete multiline input (`if ...; then`, open quote, trailing `\`).
                if matches!(
                    parse_str_with_aliases(&pending_multiline, &state.aliases),
                    Err(ParseError::Incomplete(_))
                ) {
                    continue;
                }

                let full_cmd = std::mem::take(&mut pending_multiline);
                if state.functions.contains_key("preexec") {
                    let _ = state.set_var("ORSH_PREEXEC_CMD", full_cmd.clone());
                    let _ = eval_str_flow("preexec \"$ORSH_PREEXEC_CMD\"", state, delegate.jobs);
                }

                let ts = History::now_unix_secs();
                let t0 = Instant::now();
                let flow = eval_str_flow(&full_cmd, state, delegate.jobs);
                let elapsed = t0.elapsed().as_secs().min(u32::MAX as u64) as u32;

                let histcontrol = state.get_var_str("HISTCONTROL");
                if let Some(history) = state.history.as_mut() {
                    history.push_with_control(&full_cmd, ts, elapsed, histcontrol.as_deref());
                }
                delegate.last_cmd = Some(full_cmd);
                // Invalidate git prompt cache after a command runs so working-tree edits show immediately.
                prompt_engine.git_cache.clear();

                if let ExecFlow::Exit(code) = flow {
                    state.last_status = code;
                    return code;
                }
            }
        }
    }

    state.last_status
}

/// Runs Bash `PROMPT_COMMAND` (scalar or indexed array) and Zsh `precmd` hooks
/// before rendering each primary prompt, preserving the user's `$?` (`last_status`).
pub fn run_prompt_hooks(state: &mut ShellState, jobs: &mut JobTable) {
    let saved_status = state.last_status;
    let prompt_cmds: Vec<String> = match state.scopes.get("PROMPT_COMMAND") {
        Some(entry) => match &entry.value {
            VarValue::Indexed(map) => map.values().filter(|s| !s.is_empty()).cloned().collect(),
            VarValue::Scalar(s) if !s.is_empty() => vec![s.clone()],
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    for cmd in prompt_cmds {
        let _ = eval_str_flow(&cmd, state, jobs);
    }
    if state.functions.contains_key("precmd") {
        let _ = eval_str_flow("precmd", state, jobs);
    }
    state.last_status = saved_status;
}

fn update_terminal_title(state: &ShellState) {
    if state.get_var_str("DISABLE_AUTO_TITLE").as_deref() == Some("true") {
        return;
    }
    let cwd = state
        .get_var_str("PWD")
        .unwrap_or_else(|| "orsh".to_owned());
    let home = state.get_var_str("HOME").unwrap_or_default();
    let short = if !home.is_empty() && cwd.starts_with(&home) {
        format!("~{}", &cwd[home.len()..])
    } else {
        cwd
    };
    let osc = format!("\x1b]0;orsh: {short}\x07");
    let _ = write_all_fd(1, osc.as_bytes());
}
