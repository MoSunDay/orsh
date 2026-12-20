//! Terminal (`termios`), PTY window size, and foreground process-group helpers.

use std::io;
use std::mem::MaybeUninit;
use std::os::fd::RawFd;

/// Saved terminal attributes for clean restoration after raw mode or child exec.
#[derive(Clone, Copy)]
pub struct SavedTermios {
    pub raw: libc::termios,
}

/// Returns true if `fd` refers to a terminal device.
pub fn is_tty(fd: RawFd) -> bool {
    // SAFETY: `isatty` has no memory-safety preconditions.
    unsafe { libc::isatty(fd) == 1 }
}

/// Queries current terminal attributes on `fd`.
pub fn get_termios(fd: RawFd) -> io::Result<SavedTermios> {
    let mut t = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: `t` points to valid uninitialized `libc::termios` storage.
    if unsafe { libc::tcgetattr(fd, t.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `tcgetattr` succeeded and fully initialized `t`.
    Ok(SavedTermios {
        raw: unsafe { t.assume_init() },
    })
}

/// Restores previously saved terminal attributes on `fd`.
pub fn set_termios(fd: RawFd, saved: &SavedTermios) -> io::Result<()> {
    // SAFETY: `saved.raw` is a valid `termios` snapshot.
    if unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &saved.raw) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Switches `fd` into raw interactive editing mode and returns the previous state.
pub fn enable_raw_mode(fd: RawFd) -> io::Result<SavedTermios> {
    let orig = get_termios(fd)?;
    let mut raw = orig.raw;
    raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
    raw.c_oflag |= libc::OPOST;
    raw.c_cflag |= libc::CS8;
    raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
    raw.c_cc[libc::VMIN] = 1;
    raw.c_cc[libc::VTIME] = 0;
    // SAFETY: `raw` is derived from a valid `termios` struct.
    if unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &raw) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(orig)
}

/// Queries `(cols, rows)` of the terminal attached to `fd`, falling back to `(80, 24)`.
pub fn terminal_size(fd: RawFd) -> (u16, u16) {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `TIOCGWINSZ` writes into `ws` when `fd` is a tty.
    let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) };
    if rc == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_col, ws.ws_row)
    } else {
        (80, 24)
    }
}

/// Returns the foreground process group ID associated with controlling terminal `fd`.
pub fn tcgetpgrp_fd(fd: RawFd) -> io::Result<libc::pid_t> {
    // SAFETY: POSIX `tcgetpgrp` operates only on fd.
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    if pgid < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pgid)
}

/// Transfers foreground terminal control of `fd` to process group `pgid`.
pub fn tcsetpgrp_fd(fd: RawFd, pgid: libc::pid_t) -> io::Result<()> {
    // SAFETY: `tcsetpgrp` operates only on fd and pgid.
    if unsafe { libc::tcsetpgrp(fd, pgid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Returns true if bytes are immediately readable from `fd` within `timeout_ms`.
pub fn poll_readable(fd: RawFd, timeout_ms: i32) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` is a valid single-element pollfd struct.
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(err);
    }
    Ok(rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_size_falls_back_on_non_tty() {
        let (cols, rows) = terminal_size(-1);
        assert_eq!((cols, rows), (80, 24));
    }
}
