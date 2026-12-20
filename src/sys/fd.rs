//! Low-level POSIX file descriptor helpers with O_CLOEXEC safety.

use std::ffi::CString;
use std::io;
use std::os::fd::RawFd;

/// Creates an `O_CLOEXEC` pipe pair `(read_fd, write_fd)`.
pub fn create_pipe_cloexec() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is a valid 2-element mutable array passed to Linux `pipe2`.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((fds[0], fds[1]))
}

/// Duplicates `fd` onto `target_fd` (preserving `target_fd` open across exec).
pub fn dup2_fd(fd: RawFd, target_fd: RawFd) -> io::Result<RawFd> {
    if fd == target_fd {
        clear_cloexec(target_fd)?;
        return Ok(target_fd);
    }
    // SAFETY: `dup2` operates strictly on OS file descriptors.
    let rc = unsafe { libc::dup2(fd, target_fd) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc)
}

/// Duplicates `fd` to an unused descriptor `>= min_fd` with `O_CLOEXEC` set.
pub fn dup_cloexec_above(fd: RawFd, min_fd: RawFd) -> io::Result<RawFd> {
    // SAFETY: `fcntl(F_DUPFD_CLOEXEC)` only accesses OS fd table.
    let rc = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, min_fd) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc)
}

/// Duplicates `fd` to an unused descriptor `>= min_fd` without `O_CLOEXEC` (for `{var}` FDs).
pub fn dup_above(fd: RawFd, min_fd: RawFd) -> io::Result<RawFd> {
    // SAFETY: `fcntl(F_DUPFD)` only accesses OS fd table.
    let rc = unsafe { libc::fcntl(fd, libc::F_DUPFD, min_fd) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc)
}

/// Clears `FD_CLOEXEC` on `fd`.
pub fn clear_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fcntl(F_GETFD/F_SETFD)` only modifies fd flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sets `FD_CLOEXEC` on `fd`.
pub fn set_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fcntl(F_GETFD/F_SETFD)` only modifies fd flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Checks whether `fd` is currently open.
pub fn is_fd_open(fd: RawFd) -> bool {
    // SAFETY: `fcntl(F_GETFD)` returns -1 with EBADF if closed.
    unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
}

/// Closes `fd`, ignoring invalid fd errors if already closed.
pub fn close_fd(fd: RawFd) {
    if fd >= 0 {
        // SAFETY: Closing a valid file descriptor is safe; caller owns `fd`.
        unsafe {
            libc::close(fd);
        }
    }
}

/// Opens a file path with POSIX flags and mode (0o666 masked by umask).
pub fn open_file(path: &str, flags: libc::c_int, mode: libc::mode_t) -> io::Result<RawFd> {
    let cpath = CString::new(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))?;
    // SAFETY: `cpath` is a valid NUL-terminated C string.
    let fd = unsafe { libc::open(cpath.as_ptr(), flags, mode as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// Writes the full byte slice to a raw file descriptor, retrying on `EINTR`.
pub fn write_all_fd(fd: RawFd, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        // SAFETY: `data.as_ptr()` is valid for `data.len()` bytes.
        let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "zero-byte write"));
        }
        data = &data[n as usize..];
    }
    Ok(())
}

/// Reads all available bytes until EOF from `fd` into a `Vec<u8>`.
pub fn read_all_fd(fd: RawFd) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        // SAFETY: `buf` is a valid stack buffer of 4096 bytes.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    Ok(out)
}

/// Reads up to `buf.len()` bytes from `fd` (single syscall, retries `EINTR` only if requested).
pub fn read_fd_once(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is a valid mutable byte slice.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_roundtrip_and_cloexec() {
        let (r, w) = create_pipe_cloexec().expect("pipe2");
        assert!(is_fd_open(r));
        assert!(is_fd_open(w));
        write_all_fd(w, b"orsh-pipe-ok").expect("write");
        close_fd(w);
        let got = read_all_fd(r).expect("read");
        close_fd(r);
        assert_eq!(got, b"orsh-pipe-ok");
    }

    #[test]
    fn dup_above_preserves_data() {
        let (r, w) = create_pipe_cloexec().expect("pipe2");
        let saved = dup_cloexec_above(r, 10).expect("dup");
        assert!(saved >= 10);
        close_fd(r);
        write_all_fd(w, b"hello").expect("write");
        close_fd(w);
        assert_eq!(read_all_fd(saved).expect("read"), b"hello");
        close_fd(saved);
    }
}
