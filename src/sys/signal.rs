//! POSIX signal management with async-signal-safe atomic flags.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static SIGINT_FLAG: AtomicBool = AtomicBool::new(false);
static SIGCHLD_FLAG: AtomicBool = AtomicBool::new(false);
static SIGWINCH_FLAG: AtomicBool = AtomicBool::new(false);
static PENDING_SIGNALS: AtomicU64 = AtomicU64::new(0);

extern "C" fn handle_signal(sig: libc::c_int) {
    match sig {
        libc::SIGINT => SIGINT_FLAG.store(true, Ordering::SeqCst),
        libc::SIGCHLD => SIGCHLD_FLAG.store(true, Ordering::SeqCst),
        libc::SIGWINCH => SIGWINCH_FLAG.store(true, Ordering::SeqCst),
        _ => {}
    }
    if (1..64).contains(&sig) {
        PENDING_SIGNALS.fetch_or(1u64 << (sig as u32), Ordering::SeqCst);
    }
}

fn set_handler(sig: libc::c_int, handler: libc::sighandler_t, restart: bool) {
    // SAFETY: `sigaction` struct is zero-initialized and populated with valid fields.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = if restart { libc::SA_RESTART } else { 0 };
        libc::sigaction(sig, &sa, std::ptr::null_mut());
    }
}

/// Installs interactive shell signal policy:
/// - `SIGINT` sets flag without terminating the shell
/// - `SIGCHLD` & `SIGWINCH` set atomic flags
/// - `SIGTSTP`, `SIGTTIN`, `SIGTTOU`, `SIGQUIT` ignored so shell never suspends itself
pub fn install_interactive_signals() {
    set_handler(libc::SIGINT, handle_signal as *const () as usize, false);
    set_handler(libc::SIGCHLD, handle_signal as *const () as usize, true);
    set_handler(libc::SIGWINCH, handle_signal as *const () as usize, false);
    set_handler(libc::SIGTSTP, libc::SIG_IGN, true);
    set_handler(libc::SIGTTIN, libc::SIG_IGN, true);
    set_handler(libc::SIGTTOU, libc::SIG_IGN, true);
    set_handler(libc::SIGQUIT, libc::SIG_IGN, true);
}

/// Installs a trap catcher for a specific signal number.
pub fn install_trap_handler(sig: libc::c_int) {
    if (1..64).contains(&sig) && sig != libc::SIGKILL && sig != libc::SIGSTOP {
        set_handler(sig, handle_signal as *const () as usize, false);
    }
}

/// Ignores a specific signal number.
pub fn ignore_signal(sig: libc::c_int) {
    if (1..64).contains(&sig) && sig != libc::SIGKILL && sig != libc::SIGSTOP {
        set_handler(sig, libc::SIG_IGN, true);
    }
}

/// Resets a signal to OS default disposition.
pub fn reset_signal_default(sig: libc::c_int) {
    if (1..64).contains(&sig) && sig != libc::SIGKILL && sig != libc::SIGSTOP {
        set_handler(sig, libc::SIG_DFL, false);
    }
}

/// Restores default signal dispositions in a forked child process before `exec`.
pub fn reset_child_signals() {
    for sig in [
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTSTP,
        libc::SIGTTIN,
        libc::SIGTTOU,
        libc::SIGCHLD,
        libc::SIGPIPE,
        libc::SIGTERM,
        libc::SIGHUP,
    ] {
        reset_signal_default(sig);
    }
}

pub fn take_sigint() -> bool {
    SIGINT_FLAG.swap(false, Ordering::SeqCst)
}

pub fn peek_sigint() -> bool {
    SIGINT_FLAG.load(Ordering::SeqCst)
}

pub fn clear_sigint() {
    SIGINT_FLAG.store(false, Ordering::SeqCst);
}

pub fn take_sigchld() -> bool {
    SIGCHLD_FLAG.swap(false, Ordering::SeqCst)
}

pub fn take_sigwinch() -> bool {
    SIGWINCH_FLAG.swap(false, Ordering::SeqCst)
}

/// Returns and clears the bitmask of trapped signals observed since last poll.
pub fn take_pending_signal_mask() -> u64 {
    PENDING_SIGNALS.swap(0, Ordering::SeqCst)
}

/// Maps a signal name (`INT`, `SIGINT`, `15`, etc.) to its Linux signal number.
pub fn signal_from_name(raw: &str) -> Option<libc::c_int> {
    let trimmed = raw.trim();
    if let Ok(num) = trimmed.parse::<libc::c_int>() {
        return (0..64).contains(&num).then_some(num);
    }
    let upper = trimmed.to_ascii_uppercase();
    let short = upper.strip_prefix("SIG").unwrap_or(&upper);
    let sig = match short {
        "HUP" => libc::SIGHUP,
        "INT" => libc::SIGINT,
        "QUIT" => libc::SIGQUIT,
        "ILL" => libc::SIGILL,
        "TRAP" => libc::SIGTRAP,
        "ABRT" | "IOT" => libc::SIGABRT,
        "BUS" => libc::SIGBUS,
        "FPE" => libc::SIGFPE,
        "KILL" => libc::SIGKILL,
        "USR1" => libc::SIGUSR1,
        "SEGV" => libc::SIGSEGV,
        "USR2" => libc::SIGUSR2,
        "PIPE" => libc::SIGPIPE,
        "ALRM" => libc::SIGALRM,
        "TERM" => libc::SIGTERM,
        "CHLD" | "CLD" => libc::SIGCHLD,
        "CONT" => libc::SIGCONT,
        "STOP" => libc::SIGSTOP,
        "TSTP" => libc::SIGTSTP,
        "TTIN" => libc::SIGTTIN,
        "TTOU" => libc::SIGTTOU,
        "URG" => libc::SIGURG,
        "XCPU" => libc::SIGXCPU,
        "XFSZ" => libc::SIGXFSZ,
        "VTALRM" => libc::SIGVTALRM,
        "PROF" => libc::SIGPROF,
        "WINCH" => libc::SIGWINCH,
        "IO" | "POLL" => libc::SIGIO,
        "SYS" => libc::SIGSYS,
        _ => return None,
    };
    Some(sig)
}

/// Maps a Linux signal number to its canonical short name (without `SIG`).
pub fn signal_name(sig: libc::c_int) -> Option<&'static str> {
    let name = match sig {
        libc::SIGHUP => "HUP",
        libc::SIGINT => "INT",
        libc::SIGQUIT => "QUIT",
        libc::SIGILL => "ILL",
        libc::SIGTRAP => "TRAP",
        libc::SIGABRT => "ABRT",
        libc::SIGBUS => "BUS",
        libc::SIGFPE => "FPE",
        libc::SIGKILL => "KILL",
        libc::SIGUSR1 => "USR1",
        libc::SIGSEGV => "SEGV",
        libc::SIGUSR2 => "USR2",
        libc::SIGPIPE => "PIPE",
        libc::SIGALRM => "ALRM",
        libc::SIGTERM => "TERM",
        libc::SIGCHLD => "CHLD",
        libc::SIGCONT => "CONT",
        libc::SIGSTOP => "STOP",
        libc::SIGTSTP => "TSTP",
        libc::SIGTTIN => "TTIN",
        libc::SIGTTOU => "TTOU",
        libc::SIGWINCH => "WINCH",
        _ => return None,
    };
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_name_mapping_works() {
        assert_eq!(signal_from_name("INT"), Some(libc::SIGINT));
        assert_eq!(signal_from_name("sigterm"), Some(libc::SIGTERM));
        assert_eq!(signal_from_name("9"), Some(libc::SIGKILL));
        assert_eq!(signal_name(libc::SIGINT), Some("INT"));
        assert_eq!(signal_from_name("NONEXISTENT"), None);
    }
}
