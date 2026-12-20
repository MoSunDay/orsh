//! Interactive line editor coordinating Termios raw mode, Emacs/Vi keymaps, syntax highlighting,
//! ghost autosuggestions, completion menus, fzf widgets, and custom ZLE `bindkey` callbacks.

pub mod buffer;
pub mod highlight;
pub mod render;
pub mod term;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
pub mod wcwidth;

use std::io;

use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::highlight::highlight_line;
use crate::line_editor::render::{
    build_commit_frame, build_render_frame, split_multiline_prompt, FrameInput, RenderState,
};
use crate::line_editor::term::{
    enter_raw_session, key_to_bindkey_str, leave_raw_session, read_key_event, KeyEvent,
};
use crate::state::ShellState;
use crate::sys::fd::write_all_fd;
use crate::sys::tty::terminal_size;

/// Outcome of one interactive `read_line` session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorOutcome {
    Line(String),
    Interrupted,
    Eof,
    /// Returned when a widget (e.g. `Alt+C` fzf cd) changed directory and prompt needs refresh.
    RefreshPrompt,
}

/// Interactive completion menu state managed by the completion engine (`05-2`).
#[derive(Debug, Clone, Default)]
pub struct MenuAction {
    pub menu_lines: Vec<String>,
    pub active: bool,
}

/// Dependency-injected callbacks connecting the line editor to history, autosuggest, fzf, completion, and ZLE widgets.
pub trait EditorDelegate {
    fn suggest(&mut self, buf: &str, state: &ShellState) -> Option<String> {
        let _ = (buf, state);
        None
    }
    fn history_up(&mut self, current: &str, prefix: &str, state: &ShellState) -> Option<String> {
        let _ = (current, prefix, state);
        None
    }
    fn history_down(&mut self, prefix: &str, state: &ShellState) -> Option<String> {
        let _ = (prefix, state);
        None
    }
    fn history_reset(&mut self) {}
    fn on_tab(
        &mut self,
        buf: &mut EditBuffer,
        reverse: bool,
        state: &mut ShellState,
    ) -> MenuAction {
        let _ = (buf, reverse, state);
        MenuAction::default()
    }
    fn on_menu_nav(&mut self, buf: &mut EditBuffer, key: &KeyEvent) -> Option<MenuAction> {
        let _ = (buf, key);
        None
    }
    fn clear_menu(&mut self) {}
    /// Invoked with raw mode temporarily suspended (`Ctrl+R`, `Ctrl+T`, `Alt+C`).
    fn on_fzf_history(&mut self, buf: &mut EditBuffer, state: &mut ShellState) {
        let _ = (buf, state);
    }
    fn on_fzf_file(&mut self, buf: &mut EditBuffer, state: &mut ShellState) {
        let _ = (buf, state);
    }
    fn on_fzf_cd(&mut self, state: &mut ShellState) -> bool {
        let _ = state;
        false
    }
    /// Invoked with raw mode temporarily suspended for user ZLE widgets (`bindkey '^g' xconsoler_invoke`).
    fn on_custom_widget(&mut self, widget: &str, buf: &mut EditBuffer, state: &mut ShellState) {
        let _ = (widget, buf, state);
    }
}

/// Default no-op delegate for standalone editor usage & tests.
pub struct NoopDelegate;
impl EditorDelegate for NoopDelegate {}

/// Runs an interactive raw-mode line editing session on stdin/stdout (FD 0/1).
pub fn read_line_interactive(
    prompt: &str,
    rprompt: Option<&str>,
    state: &mut ShellState,
    delegate: &mut dyn EditorDelegate,
) -> io::Result<EditorOutcome> {
    let orig_term = enter_raw_session(0)?;
    let (prefix_lines, last_prompt_line) = split_multiline_prompt(prompt);
    if !prefix_lines.is_empty() {
        let crlf = prefix_lines.replace('\n', "\r\n");
        let _ = write_all_fd(1, crlf.as_bytes());
    }

    let mut buf = EditBuffer::new();
    let mut rstate = RenderState::default();
    let mut pending_bytes: Vec<u8> = Vec::with_capacity(64);
    let mut history_prefix = String::new();
    let mut history_browsing = false;
    let mut menu = MenuAction::default();
    let mut vi_cmd_mode = false;
    let suggest_style = state.get_var_str("ZSH_AUTOSUGGEST_HIGHLIGHT_STYLE");

    let outcome = loop {
        let (cols, _) = terminal_size(1);
        let suggestion = if state.autosuggest_enabled && !buf.is_empty() && buf.at_end() {
            delegate.suggest(buf.text(), state)
        } else {
            None
        };
        let highlighted = highlight_line(buf.text(), state);
        let frame = build_render_frame(
            &FrameInput {
                prompt_last_line: last_prompt_line,
                rprompt,
                buffer: &buf,
                highlighted: &highlighted,
                suggestion: suggestion.as_deref(),
                suggestion_style: suggest_style.as_deref(),
                menu_lines: &menu.menu_lines,
                cols,
            },
            &mut rstate,
        );
        let _ = write_all_fd(1, &frame);

        let ev = match read_key_event(0, &mut pending_bytes) {
            Ok(e) => e,
            Err(_) => break EditorOutcome::Eof,
        };

        // Custom ZLE `bindkey` widget check (e.g. `^g` -> `xconsoler_invoke`)
        if let Some(bk) = key_to_bindkey_str(&ev) {
            if let Some(widget) = state.key_bindings.get(&bk).cloned() {
                leave_raw_session(0, &orig_term);
                let _ = write_all_fd(1, b"\r\n");
                delegate.on_custom_widget(&widget, &mut buf, state);
                let _ = enter_raw_session(0);
                if !prefix_lines.is_empty() {
                    let crlf = prefix_lines.replace('\n', "\r\n");
                    let _ = write_all_fd(1, crlf.as_bytes());
                }
                rstate = RenderState::default();
                continue;
            }
        }

        // Active completion menu navigation (`Tab`, `Shift+Tab`, arrows, `Enter`, `Esc`).
        if menu.active {
            if let Some(next_menu) = delegate.on_menu_nav(&mut buf, &ev) {
                menu = next_menu;
                continue;
            }
            if matches!(ev, KeyEvent::Enter) {
                menu = MenuAction::default();
                delegate.clear_menu();
                continue;
            }
            if matches!(ev, KeyEvent::Esc) {
                menu = MenuAction::default();
                delegate.clear_menu();
                continue;
            }
            menu = MenuAction::default();
            delegate.clear_menu();
        }

        // Vi command-mode navigation when `set -o vi` is active.
        if state.options.vi_mode && vi_cmd_mode {
            match ev {
                KeyEvent::Char('i') => vi_cmd_mode = false,
                KeyEvent::Char('a') => {
                    buf.move_right();
                    vi_cmd_mode = false;
                }
                KeyEvent::Char('A') => {
                    buf.move_end();
                    vi_cmd_mode = false;
                }
                KeyEvent::Char('I') => {
                    buf.move_home();
                    vi_cmd_mode = false;
                }
                KeyEvent::Char('h') | KeyEvent::Left => buf.move_left(),
                KeyEvent::Char('l') | KeyEvent::Right => buf.move_right(),
                KeyEvent::Char('0') => buf.move_home(),
                KeyEvent::Char('$') => buf.move_end(),
                KeyEvent::Char('w') => buf.move_word_right(),
                KeyEvent::Char('b') => buf.move_word_left(),
                KeyEvent::Char('x') => {
                    buf.delete_char();
                }
                KeyEvent::Char('u') => {
                    buf.undo();
                }
                KeyEvent::Enter => {
                    let commit = build_commit_frame(
                        &FrameInput {
                            prompt_last_line: last_prompt_line,
                            rprompt: None,
                            buffer: &buf,
                            highlighted: &highlighted,
                            suggestion: None,
                            suggestion_style: None,
                            menu_lines: &[],
                            cols,
                        },
                        &mut rstate,
                    );
                    let _ = write_all_fd(1, &commit);
                    break EditorOutcome::Line(buf.text().to_owned());
                }
                _ => {}
            }
            continue;
        }

        match ev {
            KeyEvent::Resize => {}
            KeyEvent::Eof => break EditorOutcome::Eof,
            KeyEvent::Esc => {
                if state.options.vi_mode {
                    vi_cmd_mode = true;
                }
            }
            KeyEvent::Enter => {
                let commit = build_commit_frame(
                    &FrameInput {
                        prompt_last_line: last_prompt_line,
                        rprompt: None,
                        buffer: &buf,
                        highlighted: &highlighted,
                        suggestion: None,
                        suggestion_style: None,
                        menu_lines: &[],
                        cols,
                    },
                    &mut rstate,
                );
                let _ = write_all_fd(1, &commit);
                delegate.history_reset();
                break EditorOutcome::Line(buf.text().to_owned());
            }
            KeyEvent::Ctrl('c') => {
                let _ = write_all_fd(1, b"^C\r\n");
                delegate.history_reset();
                break EditorOutcome::Interrupted;
            }
            KeyEvent::Ctrl('d') => {
                if buf.is_empty() {
                    let _ = write_all_fd(1, b"\r\n");
                    break EditorOutcome::Eof;
                }
                buf.delete_char();
            }
            KeyEvent::Ctrl('l') => {
                let _ = write_all_fd(1, b"\x1b[2J\x1b[H");
                if !prefix_lines.is_empty() {
                    let crlf = prefix_lines.replace('\n', "\r\n");
                    let _ = write_all_fd(1, crlf.as_bytes());
                }
                rstate = RenderState::default();
            }
            KeyEvent::Ctrl('a') | KeyEvent::Home => buf.move_home(),
            KeyEvent::Ctrl('e') | KeyEvent::End => {
                if buf.at_end() {
                    if let Some(ref s) = suggestion {
                        buf.accept_suggestion_full(s);
                    }
                } else {
                    buf.move_end();
                }
            }
            KeyEvent::Ctrl('b') | KeyEvent::Left => buf.move_left(),
            KeyEvent::Ctrl('f') | KeyEvent::Right => {
                if buf.at_end() {
                    if let Some(ref s) = suggestion {
                        buf.accept_suggestion_full(s);
                    }
                } else {
                    buf.move_right();
                }
            }
            KeyEvent::Alt('f') | KeyEvent::CtrlRight | KeyEvent::AltRight => {
                if buf.at_end() {
                    if let Some(ref s) = suggestion {
                        buf.accept_suggestion_word(s);
                    }
                } else {
                    buf.move_word_right();
                }
            }
            KeyEvent::CtrlSpace => {
                if let Some(ref s) = suggestion {
                    buf.accept_suggestion_full(s);
                }
            }
            KeyEvent::Alt('b') | KeyEvent::CtrlLeft | KeyEvent::AltLeft => buf.move_word_left(),
            KeyEvent::Backspace => {
                buf.backspace();
                history_browsing = false;
            }
            KeyEvent::Delete => {
                buf.delete_char();
                history_browsing = false;
            }
            KeyEvent::Ctrl('k') => buf.kill_to_end(),
            KeyEvent::Ctrl('u') => buf.kill_to_start(),
            KeyEvent::Ctrl('w') | KeyEvent::Alt('\x7f') => buf.kill_word_back(),
            KeyEvent::Alt('d') => buf.kill_word_forward(),
            KeyEvent::Ctrl('y') => buf.yank(),
            KeyEvent::Ctrl('_') => {
                buf.undo();
            }
            KeyEvent::Up | KeyEvent::Ctrl('p') => {
                if !history_browsing {
                    history_prefix = buf.text().to_owned();
                    history_browsing = true;
                }
                if let Some(entry) = delegate.history_up(buf.text(), &history_prefix, state) {
                    buf.set_text(entry);
                }
            }
            KeyEvent::Down | KeyEvent::Ctrl('n') => {
                if history_browsing {
                    if let Some(entry) = delegate.history_down(&history_prefix, state) {
                        buf.set_text(entry);
                    } else {
                        buf.set_text(history_prefix.clone());
                        history_browsing = false;
                    }
                }
            }
            KeyEvent::Tab => {
                menu = delegate.on_tab(&mut buf, false, state);
                history_browsing = false;
            }
            KeyEvent::BackTab => {
                menu = delegate.on_tab(&mut buf, true, state);
                history_browsing = false;
            }
            KeyEvent::Ctrl('r') => {
                leave_raw_session(0, &orig_term);
                delegate.on_fzf_history(&mut buf, state);
                let _ = enter_raw_session(0);
                rstate = RenderState::default();
            }
            KeyEvent::Ctrl('t') => {
                leave_raw_session(0, &orig_term);
                delegate.on_fzf_file(&mut buf, state);
                let _ = enter_raw_session(0);
                rstate = RenderState::default();
            }
            KeyEvent::Alt('c') => {
                leave_raw_session(0, &orig_term);
                let changed = delegate.on_fzf_cd(state);
                let _ = enter_raw_session(0);
                if changed {
                    let _ = write_all_fd(1, b"\r\n");
                    break EditorOutcome::RefreshPrompt;
                }
                rstate = RenderState::default();
            }
            KeyEvent::Paste(pasted) => {
                buf.insert_str(&pasted);
                history_browsing = false;
            }
            KeyEvent::Char(c) => {
                buf.insert_char(c);
                history_browsing = false;
            }
            _ => {}
        }
    };

    leave_raw_session(0, &orig_term);
    Ok(outcome)
}
