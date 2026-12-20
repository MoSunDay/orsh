//! Command substitution `$(...)`, process substitution `<(...)`/`>(...)`, and live expansion bridges.

use std::io::Write;
use std::os::fd::RawFd;

use crate::exec::{eval_str, run_exit_trap};
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::fd::{clear_cloexec, close_fd, create_pipe_cloexec, dup2_fd, read_all_fd};
use crate::sys::proc::{exit_raw, fork_process, waitpid_blocking, ForkResult};
use crate::sys::signal::reset_child_signals;

/// Expands command words using live `$(...)` and `<(...)`/`>(...)` callbacks.
pub fn exec_expand_words(
    words: &[String],
    state: &mut ShellState,
) -> Result<(Vec<String>, Vec<RawFd>), String> {
    let mut proc_fds = Vec::new();
    let res = {
        let mut cs = |st: &mut ShellState, cmd: &str| run_command_subst(st, cmd);
        let mut ps = |st: &mut ShellState, cmd: &str, is_in: bool| {
            let (path, fd) = run_process_subst(st, cmd, is_in)?;
            proc_fds.push(fd);
            Ok(path)
        };
        let mut cb = crate::expand::ExpandCallbacks {
            cmd_subst: &mut cs,
            proc_subst: &mut ps,
        };
        crate::expand::expand_words(words, state, &mut cb)
    };
    match res {
        Ok(ws) => Ok((ws, proc_fds)),
        Err(e) => {
            for fd in proc_fds {
                close_fd(fd);
            }
            Err(e)
        }
    }
}

/// Expands a single word without splitting/globbing and returns any live proc-subst FDs.
pub fn exec_expand_nosplit_keep_fds(
    word: &str,
    state: &mut ShellState,
) -> Result<(String, Vec<RawFd>), String> {
    let mut proc_fds = Vec::new();
    let res = {
        let mut cs = |st: &mut ShellState, cmd: &str| run_command_subst(st, cmd);
        let mut ps = |st: &mut ShellState, cmd: &str, is_in: bool| {
            let (path, fd) = run_process_subst(st, cmd, is_in)?;
            proc_fds.push(fd);
            Ok(path)
        };
        let mut cb = crate::expand::ExpandCallbacks {
            cmd_subst: &mut cs,
            proc_subst: &mut ps,
        };
        crate::expand::expand_word_nosplit(word, state, &mut cb)
    };
    match res {
        Ok(s) => Ok((s, proc_fds)),
        Err(e) => {
            for fd in proc_fds {
                close_fd(fd);
            }
            Err(e)
        }
    }
}

/// Expands a single word without splitting/globbing and cleans up any temporary proc-subst FDs.
pub fn exec_expand_nosplit(word: &str, state: &mut ShellState) -> Result<String, String> {
    let (s, fds) = exec_expand_nosplit_keep_fds(word, state)?;
    for fd in fds {
        close_fd(fd);
    }
    Ok(s)
}

/// Expands a pattern word (`case` / `[[ == ]]`).
pub fn exec_expand_pattern(word: &str, state: &mut ShellState) -> Result<String, String> {
    let mut proc_fds = Vec::new();
    let res = {
        let mut cs = |st: &mut ShellState, cmd: &str| run_command_subst(st, cmd);
        let mut ps = |st: &mut ShellState, cmd: &str, is_in: bool| {
            let (path, fd) = run_process_subst(st, cmd, is_in)?;
            proc_fds.push(fd);
            Ok(path)
        };
        let mut cb = crate::expand::ExpandCallbacks {
            cmd_subst: &mut cs,
            proc_subst: &mut ps,
        };
        crate::expand::expand_pattern_word(word, state, &mut cb)
    };
    for fd in proc_fds {
        close_fd(fd);
    }
    res
}

/// Expands an unquoted here-doc body.
pub fn exec_expand_heredoc(body: &str, state: &mut ShellState) -> Result<String, String> {
    let mut proc_fds = Vec::new();
    let res = {
        let mut cs = |st: &mut ShellState, cmd: &str| run_command_subst(st, cmd);
        let mut ps = |st: &mut ShellState, cmd: &str, is_in: bool| {
            let (path, fd) = run_process_subst(st, cmd, is_in)?;
            proc_fds.push(fd);
            Ok(path)
        };
        let mut cb = crate::expand::ExpandCallbacks {
            cmd_subst: &mut cs,
            proc_subst: &mut ps,
        };
        crate::expand::expand_heredoc_body(body, state, &mut cb)
    };
    for fd in proc_fds {
        close_fd(fd);
    }
    res
}

fn run_command_subst(state: &mut ShellState, cmd: &str) -> Result<String, String> {
    let (r, w) = create_pipe_cloexec().map_err(|e| format!("pipe: {e}"))?;
    let _ = std::io::stdout().flush();
    match fork_process() {
        Ok(ForkResult::Child) => {
            reset_child_signals();
            state.close_saved_redir_fds();
            close_fd(r);
            let _ = dup2_fd(w, 1);
            close_fd(w);
            state.in_subshell = true;
            state.subshell_level = state.subshell_level.saturating_add(1);
            if !state.options.inherit_errexit {
                state.options.errexit = false;
            }
            state.options.interactive = false;
            state.options.monitor = false;
            let mut child_jobs = JobTable::new();
            let code = eval_str(cmd, state, &mut child_jobs);
            run_exit_trap(state, &mut child_jobs);
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            exit_raw(code);
        }
        Ok(ForkResult::Parent(pid)) => {
            close_fd(w);
            let bytes = read_all_fd(r).unwrap_or_default();
            close_fd(r);
            let status = waitpid_blocking(pid, false)
                .map(|s| s.exit_code())
                .unwrap_or(1);
            state.last_status = status;
            let mut out = String::from_utf8_lossy(&bytes).into_owned();
            while out.ends_with('\n') {
                out.pop();
            }
            Ok(out)
        }
        Err(e) => {
            close_fd(r);
            close_fd(w);
            Err(format!("fork: {e}"))
        }
    }
}

fn run_process_subst(
    state: &mut ShellState,
    cmd: &str,
    is_input: bool,
) -> Result<(String, RawFd), String> {
    let (r, w) = create_pipe_cloexec().map_err(|e| format!("pipe: {e}"))?;
    match fork_process() {
        Ok(ForkResult::Child) => {
            reset_child_signals();
            state.close_saved_redir_fds();
            if is_input {
                close_fd(r);
                let _ = dup2_fd(w, 1);
                close_fd(w);
            } else {
                close_fd(w);
                let _ = dup2_fd(r, 0);
                close_fd(r);
            }
            state.in_subshell = true;
            state.subshell_level = state.subshell_level.saturating_add(1);
            if !state.options.inherit_errexit {
                state.options.errexit = false;
            }
            state.options.interactive = false;
            state.options.monitor = false;
            let mut child_jobs = JobTable::new();
            let code = eval_str(cmd, state, &mut child_jobs);
            let _ = std::io::stdout().flush();
            exit_raw(code);
        }
        Ok(ForkResult::Parent(pid)) => {
            let parent_fd = if is_input {
                close_fd(w);
                r
            } else {
                close_fd(r);
                w
            };
            let _ = clear_cloexec(parent_fd);
            state.last_bg_pid = Some(pid);
            state.procsub_pids.push(pid);
            if state.procsub_pids.len() > 32 {
                let keep_from = state.procsub_pids.len() - 16;
                let mut still_running = Vec::new();
                for &old_pid in &state.procsub_pids[..keep_from] {
                    let mut st: libc::c_int = 0;
                    let rc = unsafe { libc::waitpid(old_pid, &mut st, libc::WNOHANG) };
                    if rc == 0 {
                        still_running.push(old_pid);
                    }
                }
                still_running.extend_from_slice(&state.procsub_pids[keep_from..]);
                state.procsub_pids = still_running;
            }
            Ok((format!("/dev/fd/{parent_fd}"), parent_fd))
        }
        Err(e) => {
            close_fd(r);
            close_fd(w);
            Err(format!("fork: {e}"))
        }
    }
}
