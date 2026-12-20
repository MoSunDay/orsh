//! Redirection application with leak-free FD save/restore stack and deadlock-free here-docs.

use std::io::Write;
use std::os::fd::RawFd;

use crate::ast::{Redir, RedirTarget};
use crate::exec::{exec_expand_heredoc, exec_expand_nosplit, exec_expand_nosplit_keep_fds};
use crate::jobs::JobTable;
use crate::lexer::RedirOp;
use crate::state::ShellState;
use crate::sys::fd::{
    close_fd, create_pipe_cloexec, dup2_fd, dup_cloexec_above, is_fd_open, open_file, write_all_fd,
};

const MAX_PIPE_HEREDOC_BYTES: usize = 48 * 1024;

/// Saved file descriptor mapping to restore after a builtin or compound command completes.
#[derive(Debug)]
pub struct SavedRedirs {
    entries: Vec<(RawFd, Option<RawFd>)>,
}

impl SavedRedirs {
    pub fn restore(self) {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        for (target_fd, orig) in self.entries.into_iter().rev() {
            match orig {
                Some(saved) => {
                    let _ = dup2_fd(saved, target_fd);
                    close_fd(saved);
                }
                None => close_fd(target_fd),
            }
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
    };
    if redirs.is_empty() {
        return Ok(saved);
    }
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    for redir in redirs {
        if let Err(e) = apply_one(redir, state, jobs, save_for_restore, &mut saved) {
            if save_for_restore {
                saved.restore();
            }
            return Err(e);
        }
    }
    Ok(saved)
}

fn save_fd(
    target_fd: RawFd,
    save_for_restore: bool,
    saved: &mut SavedRedirs,
) -> Result<(), String> {
    if !save_for_restore {
        return Ok(());
    }
    if saved.entries.iter().any(|(t, _)| *t == target_fd) {
        return Ok(());
    }
    if is_fd_open(target_fd) {
        let duped =
            dup_cloexec_above(target_fd, 10).map_err(|e| format!("dup fd {target_fd}: {e}"))?;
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

    // Handle `{varname}` automatic FD allocation (fd >= 10).
    if let RedirTarget::VarFd(ref varname) = redir.target {
        let new_fd = open_redir_source(redir, state, jobs)?;
        let high_fd = dup_cloexec_above(new_fd, 10).map_err(|e| format!("alloc fd: {e}"))?;
        close_fd(new_fd);
        state.set_var(varname, high_fd.to_string())?;
        return Ok(());
    }

    let target_fd = match redir.target {
        RedirTarget::Default => default_fd,
        RedirTarget::Fd(fd) => fd,
        RedirTarget::VarFd(_) => unreachable!(),
    };

    match redir.op {
        RedirOp::BothOut | RedirOp::BothAppend => {
            let path = expand_redir_word(&redir.word, state, jobs)?;
            let flags = if redir.op == RedirOp::BothAppend {
                libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND
            } else {
                output_open_flags(&path, state.options.noclobber, false)
            };
            let fd = open_file(&path, flags, 0o666).map_err(|e| format!("{path}: {e}"))?;
            save_fd(1, save_for_restore, saved)?;
            save_fd(2, save_for_restore, saved)?;
            let r1 = dup2_fd(fd, 1);
            let r2 = dup2_fd(fd, 2);
            close_fd(fd);
            r1.and(r2).map_err(|e| format!("dup2: {e}"))?;
            Ok(())
        }
        RedirOp::DupIn | RedirOp::DupOut => {
            let word = expand_redir_word(&redir.word, state, jobs)?;
            if word == "-" {
                save_fd(target_fd, save_for_restore, saved)?;
                close_fd(target_fd);
                return Ok(());
            }
            if let Some(src_s) = word.strip_suffix('-') {
                if let Ok(src_fd) = src_s.parse::<RawFd>() {
                    save_fd(target_fd, save_for_restore, saved)?;
                    dup2_fd(src_fd, target_fd).map_err(|e| format!("{src_fd}: {e}"))?;
                    if src_fd != target_fd {
                        close_fd(src_fd);
                    }
                    return Ok(());
                }
            }
            if let Ok(src_fd) = word.parse::<RawFd>() {
                save_fd(target_fd, save_for_restore, saved)?;
                dup2_fd(src_fd, target_fd)
                    .map_err(|e| format!("{src_fd}: Bad file descriptor ({e})"))?;
                return Ok(());
            }
            // Bash extension: `>&file` (with default target fd 1) redirects both stdout & stderr!
            if redir.op == RedirOp::DupOut && matches!(redir.target, RedirTarget::Default) {
                let flags = output_open_flags(&word, state.options.noclobber, false);
                let fd = open_file(&word, flags, 0o666).map_err(|e| format!("{word}: {e}"))?;
                save_fd(1, save_for_restore, saved)?;
                save_fd(2, save_for_restore, saved)?;
                let r1 = dup2_fd(fd, 1);
                let r2 = dup2_fd(fd, 2);
                close_fd(fd);
                r1.and(r2).map_err(|e| format!("dup2: {e}"))?;
                return Ok(());
            }
            Err(format!("{word}: ambiguous redirect"))
        }
        _ => {
            let fd = open_redir_source(redir, state, jobs)?;
            save_fd(target_fd, save_for_restore, saved)?;
            let res = dup2_fd(fd, target_fd);
            close_fd(fd);
            res.map_err(|e| format!("dup2: {e}"))?;
            Ok(())
        }
    }
}

fn open_redir_source(
    redir: &Redir,
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> Result<RawFd, String> {
    match redir.op {
        RedirOp::Input => open_redir_path(&redir.word, libc::O_RDONLY, 0, state),
        RedirOp::Output => {
            let (path, fds) = exec_expand_nosplit_keep_fds(&redir.word, state)?;
            let flags = output_open_flags(&path, state.options.noclobber, false);
            let res = open_file(&path, flags, 0o666).map_err(|e| format!("{path}: {e}"));
            for fd in fds {
                close_fd(fd);
            }
            res
        }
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
            let mut content = expand_redir_word(&redir.word, state, jobs)?;
            content.push('\n');
            create_input_fd_for_bytes(content.as_bytes())
        }
        _ => Err("unsupported fd allocation redirection".to_owned()),
    }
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

fn expand_redir_word(
    word: &str,
    state: &mut ShellState,
    _jobs: &mut JobTable,
) -> Result<String, String> {
    exec_expand_nosplit(word, state)
}

fn output_open_flags(path: &str, noclobber: bool, clobber_override: bool) -> libc::c_int {
    if noclobber && !clobber_override {
        if let Ok(md) = std::fs::metadata(path) {
            if md.is_file() {
                return libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
            }
        }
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
