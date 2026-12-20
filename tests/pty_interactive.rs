//! Rust PTY integration tests exercising real interactive `orsh` sessions over Linux pseudo-terminals.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn orsh_bin() -> &'static str {
    env!("CARGO_BIN_EXE_orsh")
}

fn open_pty_pair() -> (OwnedFd, OwnedFd) {
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let ws = libc::winsize {
        ws_row: 30,
        ws_col: 100,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &ws,
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn set_nonblocking(fd: libc::c_int) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

fn read_until_contains(master: &mut fs::File, needle: &[u8], timeout: Duration) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let start = Instant::now();
    while start.elapsed() < timeout {
        match master.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(needle.len()).any(|w| w == needle) {
                    break;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn spawn_interactive(
    args: &[&str],
    histfile: &PathBuf,
    extra_env: &[(&str, &str)],
) -> (std::process::Child, fs::File) {
    let (master_fd, slave_fd) = open_pty_pair();
    let slave_raw = std::os::fd::IntoRawFd::into_raw_fd(slave_fd);
    let master_raw = std::os::fd::IntoRawFd::into_raw_fd(master_fd);
    set_nonblocking(master_raw);

    let s_in = unsafe { Stdio::from_raw_fd(libc::dup(slave_raw)) };
    let s_out = unsafe { Stdio::from_raw_fd(libc::dup(slave_raw)) };
    let s_err = unsafe { Stdio::from_raw_fd(slave_raw) };

    let mut cmd = Command::new(orsh_bin());
    cmd.args(args)
        .env("TERM", "xterm-256color")
        .env("HISTFILE", histfile)
        .stdin(s_in)
        .stdout(s_out)
        .stderr(s_err);
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }
    let child = cmd.spawn().expect("spawn interactive orsh");
    let master_file = unsafe { fs::File::from_raw_fd(master_raw) };
    (child, master_file)
}

#[test]
fn pty_renders_ys_theme_and_executes_command_and_autosuggest() {
    let tmp = std::env::temp_dir().join(format!("orsh_pty_rs_1_{}", std::process::id()));
    fs::write(&tmp, ": 1700000001:0;echo RUST_PTY_SUGGEST_OK\n").unwrap();

    let (mut child, mut master) =
        spawn_interactive(&["-i", "--norc"], &tmp, &[("ZSH_THEME", "ys")]);
    let boot = read_until_contains(&mut master, b"$ ", Duration::from_secs(3));
    assert!(boot.contains('#'), "missing ys # prefix: {boot:?}");
    assert!(boot.contains("$ "), "missing ys $ prompt: {boot:?}");

    master.write_all(b"echo RUST_PTY_SUG").unwrap();
    let ghost = read_until_contains(&mut master, b"SUGGEST_OK", Duration::from_secs(2));
    assert!(
        ghost.contains("SUGGEST_OK"),
        "autosuggest did not show: {ghost:?}"
    );

    master.write_all(b"\x1b[C\r").unwrap();
    let exec_out = read_until_contains(&mut master, b"RUST_PTY_SUGGEST_OK", Duration::from_secs(2));
    assert!(exec_out.contains("RUST_PTY_SUGGEST_OK"));

    let _ = master.write_all(b"exit\r");
    let _ = child.wait();
    let _ = fs::remove_file(&tmp);
}

#[test]
fn pty_ctrl_c_recovers_and_multiline_executes() {
    let tmp = std::env::temp_dir().join(format!("orsh_pty_rs_2_{}", std::process::id()));
    let _ = fs::remove_file(&tmp);

    let (mut child, mut master) =
        spawn_interactive(&["-i", "--norc"], &tmp, &[("ZSH_THEME", "ys")]);
    let _ = read_until_contains(&mut master, b"$ ", Duration::from_secs(3));

    master.write_all(b"sleep 20\r").unwrap();
    std::thread::sleep(Duration::from_millis(120));
    master.write_all(b"\x03").unwrap();
    let _ = read_until_contains(&mut master, b"$ ", Duration::from_secs(3));

    master.write_all(b"if true; then\r").unwrap();
    let ps2 = read_until_contains(&mut master, b"> ", Duration::from_secs(2));
    assert!(ps2.contains("> "), "missing PS2 continuation: {ps2:?}");

    master.write_all(b"echo ML_PASS\r").unwrap();
    let _ = read_until_contains(&mut master, b"> ", Duration::from_secs(2));
    master.write_all(b"fi\r").unwrap();
    let out = read_until_contains(&mut master, b"ML_PASS", Duration::from_secs(3));
    assert!(out.contains("ML_PASS"), "multiline failed: {out:?}");

    let _ = master.write_all(b"exit\r");
    let _ = child.wait();
    let _ = fs::remove_file(&tmp);
}

#[test]
fn pty_native_bash_ps1_protocol_when_zsh_theme_empty() {
    let tmp = std::env::temp_dir().join(format!("orsh_pty_rs_3_{}", std::process::id()));
    let _ = fs::remove_file(&tmp);

    let (mut child, mut master) = spawn_interactive(
        &["-i", "--norc"],
        &tmp,
        &[("ZSH_THEME", ""), ("PS1", r"BASHPROTO:\s\$ ")],
    );
    let boot = read_until_contains(&mut master, b"BASHPROTO:orsh$ ", Duration::from_secs(3));
    assert!(
        boot.contains("BASHPROTO:orsh$ "),
        "native Bash PS1 prompt missing: {boot:?}"
    );

    let _ = master.write_all(b"exit\r");
    let _ = child.wait();
    let _ = fs::remove_file(&tmp);
}

#[test]
fn pty_programmable_complete_w_and_f_and_theme_hot_switch() {
    let tmp = std::env::temp_dir().join(format!("orsh_pty_rs_4_{}", std::process::id()));
    let _ = fs::remove_file(&tmp);

    let (mut child, mut master) = spawn_interactive(&["-i", "--norc"], &tmp, &[]);
    let _ = read_until_contains(&mut master, b"$ ", Duration::from_secs(3));

    // Register programmable -W and -F completion specs and wait for sentinel output
    master
        .write_all(
            b"complete -W 'alpha beta gamma' mycmd; _fcomp() { COMPREPLY=( $(compgen -W 'deploy describe' -- \"$2\") ); }; complete -F _fcomp opsx; echo READY_COMP\r",
        )
        .unwrap();
    let _ = read_until_contains(&mut master, b"\r\nREADY_COMP", Duration::from_secs(3));
    let _ = read_until_contains(&mut master, b"$ ", Duration::from_secs(2));

    // Tab completes unique `-W` candidate (`alpha `)
    master.write_all(b"mycmd al\t").unwrap();
    let c1 = read_until_contains(&mut master, b"alpha ", Duration::from_secs(2));
    assert!(c1.contains("alpha "), "complete -W tab failed: {c1:?}");

    // Ctrl+U clears line, then `-F` opens grid menu with deploy & describe
    master.write_all(b"\x15opsx de\t").unwrap();
    let c2 = read_until_contains(&mut master, b"describe", Duration::from_secs(2));
    assert!(
        c2.contains("deploy") && c2.contains("describe"),
        "complete -F tab menu failed: {c2:?}"
    );
    master.write_all(b"\x1b\x15").unwrap();

    // Hot-switch theme -> PS1 -> avit
    master
        .write_all(b"unset ZSH_THEME; PS1='HOTSWITCH> '\r")
        .unwrap();
    let p1 = read_until_contains(&mut master, b"HOTSWITCH> ", Duration::from_secs(3));
    assert!(p1.contains("HOTSWITCH> "), "PS1 switch failed: {p1:?}");

    master.write_all(b"ZSH_THEME=avit\r").unwrap();
    let p2 = read_until_contains(&mut master, "▶".as_bytes(), Duration::from_secs(3));
    assert!(p2.contains('▶'), "avit theme switch failed: {p2:?}");

    let _ = master.write_all(b"exit\r");
    let _ = child.wait();
    let _ = fs::remove_file(&tmp);
}
