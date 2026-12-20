//! Process creation (`fork`), `execve`, process groups, and `waitpid` decoding.

use std::ffi::CString;
use std::io;
use std::ptr;

/// Result of calling `fork_process`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkResult {
    Parent(libc::pid_t),
    Child,
}

/// Decoded outcome of `waitpid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStatus {
    Exited(i32),
    Signaled(i32),
    Stopped(i32),
    Continued,
}

impl WaitStatus {
    /// Converts a wait status into the POSIX/Bash `$?` exit code (`128 + sig`).
    pub fn exit_code(self) -> i32 {
        match self {
            WaitStatus::Exited(c) => c & 0xFF,
            WaitStatus::Signaled(s) => 128 + s,
            WaitStatus::Stopped(s) => 128 + s,
            WaitStatus::Continued => 0,
        }
    }
}

/// Forks the current process.
///
/// # Safety
/// Must be invoked when the process is single-threaded (orsh is single-threaded by design).
pub fn fork_process() -> io::Result<ForkResult> {
    // SAFETY: `orsh` runs single-threaded; `fork()` safely duplicates process state.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        Err(io::Error::last_os_error())
    } else if pid == 0 {
        Ok(ForkResult::Child)
    } else {
        Ok(ForkResult::Parent(pid))
    }
}

/// Replaces the current process image via `execve`. Returns the OS error if exec fails.
pub fn execve_raw(program: &CString, argv: &[CString], envp: &[CString]) -> io::Error {
    let mut arg_ptrs: Vec<*const libc::c_char> = argv.iter().map(|s| s.as_ptr()).collect();
    arg_ptrs.push(ptr::null());
    let mut env_ptrs: Vec<*const libc::c_char> = envp.iter().map(|s| s.as_ptr()).collect();
    env_ptrs.push(ptr::null());

    // SAFETY: All CStrings live through the `execve` call and arrays are NULL-terminated.
    unsafe {
        libc::execve(program.as_ptr(), arg_ptrs.as_ptr(), env_ptrs.as_ptr());
    }
    io::Error::last_os_error()
}

/// Sets process group ID for `pid`.
pub fn set_pgid(pid: libc::pid_t, pgid: libc::pid_t) -> io::Result<()> {
    // SAFETY: POSIX `setpgid` operates only on pids.
    if unsafe { libc::setpgid(pid, pgid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sends a signal to `pid` (negative pid targets process group `-pid`).
pub fn kill_pid(pid: libc::pid_t, sig: libc::c_int) -> io::Result<()> {
    // SAFETY: POSIX `kill` syscall.
    if unsafe { libc::kill(pid, sig) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Decodes raw `waitpid` status integer.
pub fn decode_wait_status(status: libc::c_int) -> WaitStatus {
    if libc::WIFEXITED(status) {
        WaitStatus::Exited(libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        WaitStatus::Signaled(libc::WTERMSIG(status))
    } else if libc::WIFSTOPPED(status) {
        WaitStatus::Stopped(libc::WSTOPSIG(status))
    } else {
        WaitStatus::Continued
    }
}

/// Blocks waiting for `pid` to exit or stop (handling `EINTR`).
pub fn waitpid_blocking(pid: libc::pid_t, untraced: bool) -> io::Result<WaitStatus> {
    let flags = if untraced { libc::WUNTRACED } else { 0 };
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: `status` is a valid stack integer.
        let rc = unsafe { libc::waitpid(pid, &mut status, flags) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        return Ok(decode_wait_status(status));
    }
}

/// Polls any child process state change without blocking (`WNOHANG | WUNTRACED | WCONTINUED`).
pub fn waitpid_any_nohang() -> io::Result<Option<(libc::pid_t, WaitStatus)>> {
    let mut status: libc::c_int = 0;
    let flags = libc::WNOHANG | libc::WUNTRACED | libc::WCONTINUED;
    // SAFETY: `status` is a valid stack integer.
    let rc = unsafe { libc::waitpid(-1, &mut status, flags) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ECHILD) {
            return Ok(None);
        }
        return Err(err);
    }
    if rc == 0 {
        return Ok(None);
    }
    Ok(Some((rc, decode_wait_status(status))))
}

/// Immediately terminates the current process (child path) without running parent destructors.
pub fn exit_raw(code: i32) -> ! {
    // SAFETY: `_exit` terminates the calling process immediately.
    unsafe { libc::_exit(code) }
}

pub fn get_pid() -> libc::pid_t {
    // SAFETY: `getpid` is always safe.
    unsafe { libc::getpid() }
}

pub fn get_ppid() -> libc::pid_t {
    // SAFETY: `getppid` is always safe.
    unsafe { libc::getppid() }
}

pub fn get_euid() -> libc::uid_t {
    // SAFETY: `geteuid` is always safe.
    unsafe { libc::geteuid() }
}

pub fn get_uid() -> libc::uid_t {
    // SAFETY: `getuid` is always safe.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_and_wait_exit_code() {
        match fork_process().expect("fork") {
            ForkResult::Child => exit_raw(42),
            ForkResult::Parent(pid) => {
                let st = waitpid_blocking(pid, false).expect("waitpid");
                assert_eq!(st, WaitStatus::Exited(42));
                assert_eq!(st.exit_code(), 42);
            }
        }
    }
}
