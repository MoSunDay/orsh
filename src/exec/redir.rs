//! Redirection application with leak-free FD save/restore stack and deadlock-free here-docs.

use std::io::Write;
use std::os::fd::RawFd;

use crate::ast::{Redir, RedirTarget};
use crate::exec::{exec_expand_heredoc, exec_expand_nosplit, exec_expand_nosplit_keep_fds};
use crate::jobs::JobTable;
use crate::lexer::RedirOp;
use crate::state::var::VarValue;
use crate::state::ShellState;
use crate::sys::fd::{
    close_fd, create_pipe_cloexec, dup2_fd, dup_above, dup_cloexec_above, is_fd_open, open_file,
    write_all_fd,
};

const MAX_PIPE_HEREDOC_BYTES: usize = 48 * 1024;

/// Saved file descriptor mapping to restore after a builtin or compound command completes.
#[derive(Debug)]
pub struct SavedRedirs {
    entries: Vec<(RawFd, Option<RawFd>)>,
    redirected_stdin: bool,
}

impl SavedRedirs {
    pub fn restore(self, state: &mut ShellState) {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        for (target_fd, orig) in self.entries.into_iter().rev() {
            match orig {
                Some(saved) => {
                    let _ = dup2_fd(saved, target_fd);
                    close_fd(saved);
                    if let Some(pos) = state.saved_redir_fds.iter().rposition(|&f| f == saved) {
                        state.saved_redir_fds.remove(pos);
                    }
                }
                None => close_fd(target_fd),
            }
        }
        if self.redirected_stdin && state.stdin_redir_depth > 0 {
            state.stdin_redir_depth -= 1;
        }
    }
}

/// Applies all `redirs` in left-to-right Bash order.
/// When `save_for_restore` is true (in-process builtins/compound commands), original FDs are saved.
pub fn apply_redirs(
    redirs: &[Redir],
    state: &mut ShellState,
    jobs: &mut JobTable,
    save_for_restore: bool,
) -> Result<SavedRedirs, String> {
    let mut saved = SavedRedirs {
        entries: Vec::new(),
        redirected_stdin: false,
    };
    if redirs.is_empty() {
        return Ok(saved);
    }
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    for redir in redirs {
        if let Err(e) = apply_one(redir, state, jobs, save_for_restore, &mut saved) {
            if save_for_restore {
                saved.restore(state);
            }
            return Err(e);
        }
    }
    Ok(saved)
}

fn save_fd(
    target_fd: RawFd,
    save_for_restore: bool,
    state: &mut ShellState,
    saved: &mut SavedRedirs,
) -> Result<(), String> {
    if !save_for_restore {
        return Ok(());
    }
    if target_fd == 0 && !saved.redirected_stdin {
        saved.redirected_stdin = true;
        state.stdin_redir_depth += 1;
    }
    if saved.entries.iter().any(|(t, _)| *t == target_fd) {
        return Ok(());
    }
    if is_fd_open(target_fd) {
        let duped = dup_cloexec_above(target_fd, 64)
            .or_else(|_| dup_cloexec_above(target_fd, 10))
            .map_err(|e| format!("dup fd {target_fd}: {e}"))?;
        state.saved_redir_fds.push(duped);
        saved.entries.push((target_fd, Some(duped)));
    } else {
        saved.entries.push((target_fd, None));
    }
    Ok(())
}

fn apply_one(
    redir: &Redir,
    state: &mut ShellState,
    jobs: &mut JobTable,
    save_for_restore: bool,
    saved: &mut SavedRedirs,
) -> Result<(), String> {
    let default_fd = match redir.op {
        RedirOp::Input
        | RedirOp::ReadWrite
        | RedirOp::DupIn
        | RedirOp::HereDoc { .. }
        | RedirOp::HereString => 0,
        RedirOp::Output
        | RedirOp::Clobber
        | RedirOp::Append
        | RedirOp::DupOut
        | RedirOp::BothOut
        | RedirOp::BothAppend => 1,
    };

    // Handle `{varname}` automatic FD allocation (fd >= 10) and close/dup/move.
    if let RedirTarget::VarFd(ref varname) = redir.target {
        return apply_var_fd(varname, redir, state, jobs, save_for_restore, saved);
    }

    let target_fd = match redir.target {
        RedirTarget::Default => default_fd,
        RedirTarget::Fd(fd) => fd,
        RedirTarget::VarFd(_) => unreachable!(),
    };

    match redir.op {
        RedirOp::BothOut | RedirOp::BothAppend => {
            let path = exec_expand_nosplit(&redir.word, state)?;
            let flags = if redir.op == RedirOp::BothAppend {
                libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND
            } else {
                output_open_flags(&path, state.options.noclobber)
            };
            let fd = open_file(&path, flags, 0o666).map_err(|e| format!("{path}: {e}"))?;
            save_fd(1, save_for_restore, state, saved)?;
            save_fd(2, save_for_restore, state, saved)?;
            let r1 = dup2_fd(fd, 1);
            let r2 = dup2_fd(fd, 2);
            if fd != 1 && fd != 2 {
                close_fd(fd);
            }
            r1.and(r2).map_err(|e| format!("dup2: {e}"))?;
            Ok(())
        }
        RedirOp::DupIn | RedirOp::DupOut => {
            let word = exec_expand_nosplit(&redir.word, state)?;
            if word == "-" {
                save_fd(target_fd, save_for_restore, state, saved)?;
                close_fd(target_fd);
                return Ok(());
            }
            let (src_str, move_fd) = match word.strip_suffix('-') {
                Some(s) => (s, true),
                None => (word.as_str(), false),
            };
            if let Ok(src_fd) = src_str.parse::<RawFd>() {
                if !is_fd_open(src_fd) || state.saved_redir_fds.contains(&src_fd) {
                    return Err(format!("{}: Bad file descriptor", redir.word));
                }
                save_fd(target_fd, save_for_restore, state, saved)?;
                dup2_fd(src_fd, target_fd)
                    .map_err(|_| format!("{}: Bad file descriptor", redir.word))?;
                if move_fd && src_fd != target_fd {
                    close_fd(src_fd);
                }
                return Ok(());
            }
            // Bash extension: `>&file` (with default target fd 1) redirects both stdout & stderr!
            if redir.op == RedirOp::DupOut && matches!(redir.target, RedirTarget::Default) {
                let flags = output_open_flags(&word, state.options.noclobber);
                let fd = open_file(&word, flags, 0o666).map_err(|e| format!("{word}: {e}"))?;
                save_fd(1, save_for_restore, state, saved)?;
                save_fd(2, save_for_restore, state, saved)?;
                let r1 = dup2_fd(fd, 1);
                let r2 = dup2_fd(fd, 2);
                if fd != 1 && fd != 2 {
                    close_fd(fd);
                }
                r1.and(r2).map_err(|e| format!("dup2: {e}"))?;
                return Ok(());
            }
            Err(format!("{word}: ambiguous redirect"))
        }
        _ => {
            let fd = open_redir_source(redir, state, jobs)?;
            save_fd(target_fd, save_for_restore, state, saved)?;
            let res = dup2_fd(fd, target_fd);
            if fd != target_fd {
                close_fd(fd);
            }
            res.map_err(|e| format!("dup2: {e}"))?;
            Ok(())
        }
    }
}

fn apply_var_fd(
    varname: &str,
    redir: &Redir,
    state: &mut ShellState,
    jobs: &mut JobTable,
    save_for_restore: bool,
    saved: &mut SavedRedirs,
) -> Result<(), String> {
    if matches!(redir.op, RedirOp::DupIn | RedirOp::DupOut) {
        let word = exec_expand_nosplit(&redir.word, state)?;
        if word == "-" {
            let fd = get_var_fd_val(varname, state)
                .and_then(|s| s.parse::<RawFd>().ok())
                .filter(|&f| f >= 0)
                .ok_or_else(|| format!("{varname}: Bad file descriptor"))?;
            save_fd(fd, save_for_restore, state, saved)?;
            close_fd(fd);
            return Ok(());
        }
        let (src_str, move_fd) = match word.strip_suffix('-') {
            Some(s) => (s, true),
            None => (word.as_str(), false),
        };
        if let Ok(src_fd) = src_str.parse::<RawFd>() {
            let high_fd = dup_above(src_fd, 10).map_err(|e| format!("{src_fd}: {e}"))?;
            if let Err(e) = set_var_fd_val(varname, high_fd, state) {
                close_fd(high_fd);
                return Err(e);
            }
            if move_fd && src_fd != high_fd {
                close_fd(src_fd);
            }
            if save_for_restore && state.options.varredir_close {
                saved.entries.push((high_fd, None));
            }
            return Ok(());
        }
        return Err(format!("{word}: ambiguous redirect"));
    }

    let new_fd = open_redir_source(redir, state, jobs)?;
    let high_fd = dup_above(new_fd, 10)
        .inspect(|_| close_fd(new_fd))
        .map_err(|e| {
            close_fd(new_fd);
            format!("alloc fd: {e}")
        })?;
    if let Err(e) = set_var_fd_val(varname, high_fd, state) {
        close_fd(high_fd);
        return Err(e);
    }
    if save_for_restore && state.options.varredir_close {
        saved.entries.push((high_fd, None));
    }
    Ok(())
}

fn get_var_fd_val(varname: &str, state: &mut ShellState) -> Option<String> {
    if let Some((base, sub)) = split_var_fd_sub(varname) {
        return match state.scopes.get(base)?.clone().value {
            VarValue::Assoc(m) => m.get(sub).cloned(),
            VarValue::Indexed(m) => {
                let idx = crate::arith::eval_arith(sub, state).ok()?;
                m.get(&(idx as usize)).cloned()
            }
            _ => None,
        };
    }
    state.get_var_str(varname)
}

fn set_var_fd_val(varname: &str, fd: RawFd, state: &mut ShellState) -> Result<(), String> {
    if let Some((base, sub)) = split_var_fd_sub(varname) {
        let idx_num = (!state.scopes.get(base).is_some_and(|e| e.is_assoc()))
            .then(|| crate::arith::eval_arith(sub, state).unwrap_or(0));
        return state
            .scopes
            .set_array_elem(base, sub, idx_num, fd.to_string(), false);
    }
    state.set_var(varname, fd.to_string())
}

fn split_var_fd_sub(varname: &str) -> Option<(&str, &str)> {
    let (base, rest) = varname.split_once('[')?;
    Some((base, rest.strip_suffix(']')?))
}

fn open_redir_source(
    redir: &Redir,
    state: &mut ShellState,
    _jobs: &mut JobTable,
) -> Result<RawFd, String> {
    match redir.op {
        RedirOp::Input => open_redir_path(&redir.word, libc::O_RDONLY, 0, state),
        RedirOp::Output => open_redir_output(&redir.word, state),
        RedirOp::Clobber => open_redir_path(
            &redir.word,
            libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
            0o666,
            state,
        ),
        RedirOp::Append => open_redir_path(
            &redir.word,
            libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
            0o666,
            state,
        ),
        RedirOp::ReadWrite => {
            open_redir_path(&redir.word, libc::O_RDWR | libc::O_CREAT, 0o666, state)
        }
        RedirOp::HereDoc { .. } => {
            let content = match &redir.heredoc {
                Some(hd) if hd.quoted => hd.content.clone(),
                Some(hd) => exec_expand_heredoc(&hd.content, state)?,
                None => String::new(),
            };
            create_input_fd_for_bytes(content.as_bytes())
        }
        RedirOp::HereString => {
            let mut content = exec_expand_nosplit(&redir.word, state)?;
            content.push('\n');
            create_input_fd_for_bytes(content.as_bytes())
        }
        _ => Err("unsupported fd allocation redirection".to_owned()),
    }
}

fn open_redir_output(word: &str, state: &mut ShellState) -> Result<RawFd, String> {
    let (path, fds) = exec_expand_nosplit_keep_fds(word, state)?;
    let flags = output_open_flags(&path, state.options.noclobber);
    let res = open_file(&path, flags, 0o666).map_err(|e| format!("{path}: {e}"));
    for fd in fds {
        close_fd(fd);
    }
    res
}

fn open_redir_path(
    word: &str,
    flags: libc::c_int,
    mode: libc::mode_t,
    state: &mut ShellState,
) -> Result<RawFd, String> {
    let (path, fds) = exec_expand_nosplit_keep_fds(word, state)?;
    let res = open_file(&path, flags, mode).map_err(|e| format!("{path}: {e}"));
    for fd in fds {
        close_fd(fd);
    }
    res
}

fn output_open_flags(path: &str, noclobber: bool) -> libc::c_int {
    if noclobber && std::fs::metadata(path).is_ok_and(|md| md.is_file()) {
        return libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
    }
    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC
}

/// Creates a readable FD containing `bytes` without risking pipe buffer deadlock for large payloads.
fn create_input_fd_for_bytes(bytes: &[u8]) -> Result<RawFd, String> {
    if bytes.len() <= MAX_PIPE_HEREDOC_BYTES {
        let (r, w) = create_pipe_cloexec().map_err(|e| format!("pipe: {e}"))?;
        let res = write_all_fd(w, bytes);
        close_fd(w);
        if let Err(e) = res {
            close_fd(r);
            return Err(format!("heredoc write: {e}"));
        }
        return Ok(r);
    }
    // Large here-doc: use unlinked temporary file so any size works with zero deadlock.
    let path = format!(
        "/tmp/.orsh_hd_{}_{}",
        crate::sys::proc::get_pid(),
        crate::sys::unix_now_secs()
    );
    let fd = open_file(&path, libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC, 0o600)
        .map_err(|e| format!("heredoc tmp: {e}"))?;
    let _ = std::fs::remove_file(&path);
    if let Err(e) = write_all_fd(fd, bytes) {
        close_fd(fd);
        return Err(format!("heredoc tmp write: {e}"));
    }
    // SAFETY: Seeking valid fd back to byte 0 before returning to reader.
    unsafe {
        libc::lseek(fd, 0, libc::SEEK_SET);
    }
    Ok(fd)
}
