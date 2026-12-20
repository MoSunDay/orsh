//! Native POSIX/Linux system primitives backed strictly by `libc`.

pub mod fd;
pub mod proc;
pub mod signal;
pub mod tty;

use std::ffi::{CStr, CString};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Resolves current user login name via `$USER` or `getpwuid`.
pub fn current_username() -> String {
    if let Ok(u) = std::env::var("USER") {
        if !u.is_empty() {
            return u;
        }
    }
    let uid = proc::get_euid();
    // SAFETY: `getpwuid` returns NULL or pointer to static passwd entry in single-threaded shell.
    let pw = unsafe { libc::getpwuid(uid) };
    if !pw.is_null() {
        // SAFETY: `pw_name` is a valid NUL-terminated C string when `pw` is non-null.
        let name = unsafe { CStr::from_ptr((*pw).pw_name) };
        if let Ok(s) = name.to_str() {
            return s.to_owned();
        }
    }
    uid.to_string()
}

/// Resolves a user's home directory via `getpwnam` (used for `~user` expansion).
pub fn user_home_dir(user: &str) -> Option<String> {
    let cname = CString::new(user).ok()?;
    // SAFETY: `cname` is NUL-terminated; single-threaded shell safely reads static passwd.
    let pw = unsafe { libc::getpwnam(cname.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` is a valid NUL-terminated C string when `pw` is non-null.
    let dir = unsafe { CStr::from_ptr((*pw).pw_dir) };
    dir.to_str().ok().map(str::to_owned)
}

/// Resolves local machine hostname via `gethostname`.
pub fn current_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a 256-byte mutable buffer.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        return String::from_utf8_lossy(&buf[..end]).into_owned();
    }
    "localhost".to_owned()
}

/// Returns local wall-clock `(hour, min, sec)` with zero heap allocations.
pub fn local_hms() -> (u8, u8, u8) {
    let mut now: libc::time_t = 0;
    // SAFETY: `time` writes current epoch seconds into `now`.
    unsafe { libc::time(&mut now) };
    let mut tm = MaybeUninit::<libc::tm>::uninit();
    // SAFETY: `localtime_r` is thread-safe and fills `tm`.
    let res = unsafe { libc::localtime_r(&now, tm.as_mut_ptr()) };
    if res.is_null() {
        return (0, 0, 0);
    }
    // SAFETY: `localtime_r` succeeded and initialized `tm`.
    let tm = unsafe { tm.assume_init() };
    (tm.tm_hour as u8, tm.tm_min as u8, tm.tm_sec as u8)
}

/// Formats local time using POSIX `strftime`.
pub fn format_local_time(fmt: &str) -> String {
    let Ok(cfmt) = CString::new(fmt) else {
        return String::new();
    };
    let mut now: libc::time_t = 0;
    // SAFETY: `time` writes epoch seconds.
    unsafe { libc::time(&mut now) };
    let mut tm = MaybeUninit::<libc::tm>::uninit();
    // SAFETY: `localtime_r` initializes `tm`.
    if unsafe { libc::localtime_r(&now, tm.as_mut_ptr()) }.is_null() {
        return String::new();
    }
    // SAFETY: `tm` is initialized.
    let tm = unsafe { tm.assume_init() };
    let mut buf = [0u8; 128];
    // SAFETY: `buf` is 128 bytes and `cfmt` is NUL-terminated.
    let len = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), cfmt.as_ptr(), &tm) };
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

/// Returns current Unix epoch seconds.
pub fn unix_now_secs() -> u64 {
    let mut now: libc::time_t = 0;
    // SAFETY: `time` writes epoch seconds into `now`.
    unsafe { libc::time(&mut now) };
    now.max(0) as u64
}

/// Checks if `path` exists as a regular file (or symlink to regular file) and is executable.
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut st = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `cpath` is NUL-terminated and `st` is valid output storage.
    if unsafe { libc::stat(cpath.as_ptr(), st.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: `stat` succeeded.
    let st = unsafe { st.assume_init() };
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return false;
    }
    // SAFETY: `access(X_OK)` checks effective execute permission.
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

/// Fast POSIX `lstat` returning raw `libc::stat` without allocating `std::fs::Metadata`.
pub fn fast_lstat(path: &Path) -> Option<libc::stat> {
    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `cpath` is NUL-terminated and `st` is valid output storage.
    if unsafe { libc::lstat(cpath.as_ptr(), st.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: `lstat` succeeded.
    Some(unsafe { st.assume_init() })
}

/// Gets or sets process umask.
pub fn set_umask(new_mask: libc::mode_t) -> libc::mode_t {
    // SAFETY: POSIX `umask` is always safe.
    unsafe { libc::umask(new_mask) }
}

pub fn get_umask() -> libc::mode_t {
    let old = set_umask(0);
    set_umask(old);
    old
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_user_and_time_queries_work() {
        assert!(!current_username().is_empty());
        assert!(!current_hostname().is_empty());
        let (h, m, s) = local_hms();
        assert!(h < 24 && m < 60 && s < 60);
        assert!(is_executable_file(Path::new("/bin/sh")));
    }
}
