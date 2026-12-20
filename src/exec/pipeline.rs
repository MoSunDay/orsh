//! Pipeline orchestration, external command `$PATH` resolution, `execve`, and process-group wait.

use std::ffi::CString;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use crate::ast::{Command, Pipeline};
use crate::exec::{eval_command, ExecFlow};
use crate::jobs::{JobStatus, JobTable};
use crate::state::ShellState;
use crate::sys::fd::{close_fd, create_pipe_cloexec, dup2_fd, dup_cloexec_above};
use crate::sys::is_executable_file;
use crate::sys::proc::{
    execve_raw, exit_raw, fork_process, get_pid, set_pgid, waitpid_blocking, ForkResult, WaitStatus,
};
use crate::sys::signal::reset_child_signals;
use crate::sys::tty::{is_tty, tcsetpgrp_fd};

/// Executes a pipeline (`!`, `time`, `cmd1 | cmd2 | ...`) respecting `pipefail` and `PIPESTATUS`.
pub fn eval_pipeline(
    pipe: &Pipeline,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    let start_t = pipe.timed.then(Instant::now);

    let flow = if pipe.segments.is_empty() {
        let code = i32::from(pipe.negated);
        state.pipestatus = vec![0];
        state.last_status = code;
        ExecFlow::Normal(code)
    } else if pipe.segments.len() == 1 {
        let f = eval_command(
            &pipe.segments[0].command,
            state,
            jobs,
            in_cond || pipe.negated,
        );
        match f {
            ExecFlow::Normal(code) => {
                state.pipestatus = vec![code];
                let final_code = if pipe.negated {
                    i32::from(code == 0)
                } else {
                    code
                };
                state.last_status = final_code;
                ExecFlow::Normal(final_code)
            }
            other => other,
        }
    } else {
        eval_multi_stage(pipe, state, jobs)
    };

    if let Some(t0) = start_t {
        let elapsed = t0.elapsed().as_secs_f64();
        let _ = writeln!(std::io::stderr(), "\nreal\t{elapsed:.3}s");
    }
    flow
}

fn eval_multi_stage(pipe: &Pipeline, state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let n = pipe.segments.len();
    let mut pipes: Vec<(i32, i32)> = Vec::with_capacity(n - 1);
    for _ in 0..n - 1 {
        match create_pipe_cloexec() {
            Ok(p) => pipes.push(p),
            Err(e) => {
                for (r, w) in pipes {
                    close_fd(r);
                    close_fd(w);
                }
                let _ = writeln!(std::io::stderr(), "orsh: pipe: {e}");
                state.last_status = 1;
                return ExecFlow::Normal(1);
            }
        }
    }

    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    let shell_pgid = get_pid();
    let interactive_tty = state.options.monitor && !state.in_subshell && is_tty(0);
    let run_last_in_proc = state.options.lastpipe && !state.options.monitor;
    let fork_count = if run_last_in_proc { n - 1 } else { n };
    let mut pgid: libc::pid_t = 0;
    let mut pids = Vec::with_capacity(fork_count);

    for (idx, seg) in pipe.segments.iter().take(fork_count).enumerate() {
        match fork_process() {
            Ok(ForkResult::Child) => {
                let child_pid = get_pid();
                let target_pgid = if pgid == 0 { child_pid } else { pgid };
                if interactive_tty {
                    let _ = set_pgid(child_pid, target_pgid);
                }
                reset_child_signals();
                state.close_saved_redir_fds();
                state.in_subshell = true;
                state.options.interactive = false;
                state.options.monitor = false;

                if idx > 0 {
                    let _ = dup2_fd(pipes[idx - 1].0, 0);
                }
                if idx + 1 < n {
                    let _ = dup2_fd(pipes[idx].1, 1);
                    if seg.pipe_stderr {
                        let _ = dup2_fd(pipes[idx].1, 2);
                    }
                }
                for &(r, w) in &pipes {
                    close_fd(r);
                    close_fd(w);
                }
                if matches!(seg.command, Command::Simple(_)) && !state.traps.contains_key("EXIT") {
                    state.exec_in_place = true;
                }

                let code = match eval_command(&seg.command, state, jobs, false) {
                    ExecFlow::Normal(c) | ExecFlow::Return(c) | ExecFlow::Exit(c) => c,
                    ExecFlow::Break(_) | ExecFlow::Continue(_) => 0,
                };
                let _ = std::io::stdout().flush();
                let _ = std::io::stderr().flush();
                exit_raw(code);
            }
            Ok(ForkResult::Parent(pid)) => {
                if pgid == 0 {
                    pgid = pid;
                }
                if interactive_tty {
                    let _ = set_pgid(pid, pgid);
                }
                pids.push(pid);
            }
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "orsh: fork: {e}");
            }
        }
    }

    let last_in_fd = run_last_in_proc.then(|| pipes[n - 2].0);
    for (idx, (r, w)) in pipes.into_iter().enumerate() {
        if !(run_last_in_proc && idx == n - 2) {
            close_fd(r);
        }
        close_fd(w);
    }

    let last_flow = last_in_fd.map(|in_fd| {
        let saved_stdin = dup_cloexec_above(0, 64)
            .or_else(|_| dup_cloexec_above(0, 10))
            .ok();
        if let Some(sfd) = saved_stdin {
            state.saved_redir_fds.push(sfd);
        }
        let _ = dup2_fd(in_fd, 0);
        if in_fd != 0 {
            close_fd(in_fd);
        }
        let f = eval_command(&pipe.segments[n - 1].command, state, jobs, false);
        match saved_stdin {
            Some(sfd) => {
                let _ = dup2_fd(sfd, 0);
                close_fd(sfd);
                if let Some(pos) = state.saved_redir_fds.iter().rposition(|&fd| fd == sfd) {
                    state.saved_redir_fds.remove(pos);
                }
            }
            None => close_fd(0),
        }
        f
    });

    if interactive_tty && pgid > 0 {
        let _ = tcsetpgrp_fd(0, pgid);
    }

    let mut statuses = Vec::with_capacity(n);
    let mut stopped_sig = None;
    for &pid in &pids {
        match waitpid_blocking(pid, interactive_tty) {
            Ok(WaitStatus::Stopped(sig)) => {
                stopped_sig = Some(sig);
                statuses.push(128 + sig);
            }
            Ok(st) => statuses.push(st.exit_code()),
            Err(_) => statuses.push(1),
        }
    }
    if let Some(f) = last_flow {
        statuses.push(f.code());
    }

    if interactive_tty {
        let _ = tcsetpgrp_fd(0, shell_pgid);
    }

    if let Some(sig) = stopped_sig {
        let jid = jobs.add_job(pgid, pids, "pipeline".to_owned(), JobStatus::Stopped(sig));
        let _ = writeln!(std::io::stderr(), "\n[{jid}]+  Stopped");
    }

    state.pipestatus = statuses.clone();
    let mut code = if state.options.pipefail {
        statuses
            .iter()
            .rev()
            .copied()
            .find(|&c| c != 0)
            .unwrap_or(0)
    } else {
        statuses.last().copied().unwrap_or(0)
    };
    if pipe.negated {
        code = i32::from(code == 0);
    }
    state.last_status = code;
    match last_flow {
        Some(f) if !matches!(f, ExecFlow::Normal(_)) => f,
        _ => ExecFlow::Normal(code),
    }
}

/// Resolves an external executable via `/` path or `$PATH` with `state.cmd_hash` cache.
pub fn resolve_command_path(cmd: &str, state: &mut ShellState) -> Result<String, (i32, String)> {
    if cmd.is_empty() {
        return Err((127, "orsh: : command not found".to_owned()));
    }
    if cmd.contains('/') {
        let p = Path::new(cmd);
        if !p.exists() {
            return Err((127, format!("orsh: {cmd}: No such file or directory")));
        }
        if p.is_dir() {
            return Err((126, format!("orsh: {cmd}: Is a directory")));
        }
        if !is_executable_file(p) {
            return Err((126, format!("orsh: {cmd}: Permission denied")));
        }
        return Ok(cmd.to_owned());
    }

    if state.options.hashall {
        if let Some(cached) = state.cmd_hash.get(cmd) {
            if is_executable_file(Path::new(cached)) {
                return Ok(cached.clone());
            }
        }
    }

    let path_env = state.get_var_str("PATH").unwrap_or_default();
    let mut found_non_exec = None;
    for dir in path_env.split(':') {
        let base = if dir.is_empty() { "." } else { dir };
        let full = if base == "/" {
            format!("/{cmd}")
        } else {
            format!("{base}/{cmd}")
        };
        let p = Path::new(&full);
        if is_executable_file(p) {
            if state.options.hashall {
                state.cmd_hash.insert(cmd.to_owned(), full.clone());
            }
            return Ok(full);
        }
        if found_non_exec.is_none() && p.is_file() {
            found_non_exec = Some(full);
        }
    }
    if let Some(p) = found_non_exec {
        return Err((126, format!("orsh: {p}: Permission denied")));
    }
    Err((127, format!("orsh: {cmd}: command not found")))
}

/// Replaces the current subshell/background/pipeline child process directly with `path` (no extra fork).
pub fn exec_external_in_place(
    path: &str,
    argv: &[String],
    temp_env: &[(String, String)],
    redirs: &[crate::ast::Redir],
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let c_path = match CString::new(path) {
        Ok(c) => c,
        Err(_) => exit_raw(126),
    };
    let c_argv: Vec<CString> = argv
        .iter()
        .filter_map(|a| CString::new(a.as_str()).ok())
        .collect();
    let c_envp = state.export_env_cstrings(temp_env);
    if let Err(e) = crate::exec::redir::apply_redirs(redirs, state, jobs, false) {
        let _ = writeln!(std::io::stderr(), "orsh: {e}");
        exit_raw(1);
    }
    let err = execve_raw(&c_path, &c_argv, &c_envp);
    if err.raw_os_error() == Some(libc::ENOEXEC) {
        let sh = CString::new("/bin/sh").unwrap();
        let mut sh_argv = Vec::with_capacity(c_argv.len() + 1);
        sh_argv.push(sh.clone());
        sh_argv.push(c_path);
        sh_argv.extend_from_slice(&c_argv[1..]);
        let _ = execve_raw(&sh, &sh_argv, &c_envp);
    }
    let code = if err.raw_os_error() == Some(libc::ENOENT) {
        127
    } else {
        126
    };
    let _ = writeln!(std::io::stderr(), "orsh: {path}: {err}");
    exit_raw(code);
}

/// Forks and executes a single external command, managing process group, TTY, and `Ctrl+Z` stops.
pub fn spawn_external_command(
    path: &str,
    argv: &[String],
    temp_env: &[(String, String)],
    redirs: &[crate::ast::Redir],
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> i32 {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    let shell_pgid = get_pid();
    let interactive_tty = state.options.monitor && !state.in_subshell && is_tty(0);

    match fork_process() {
        Ok(ForkResult::Child) => {
            let pid = get_pid();
            if interactive_tty {
                let _ = set_pgid(pid, pid);
                let _ = tcsetpgrp_fd(0, pid);
            }
            reset_child_signals();
            state.close_saved_redir_fds();
            state.in_subshell = true;
            exec_external_in_place(path, argv, temp_env, redirs, state, jobs);
        }
        Ok(ForkResult::Parent(child_pid)) => {
            if interactive_tty {
                let _ = set_pgid(child_pid, child_pid);
                let _ = tcsetpgrp_fd(0, child_pid);
            }
            let wait_res = waitpid_blocking(child_pid, interactive_tty);
            if interactive_tty {
                let _ = tcsetpgrp_fd(0, shell_pgid);
            }
            match wait_res {
                Ok(WaitStatus::Stopped(sig)) => {
                    let cmd_desc = argv.join(" ");
                    let jid = jobs.add_job(
                        child_pid,
                        vec![child_pid],
                        cmd_desc,
                        JobStatus::Stopped(sig),
                    );
                    let _ = writeln!(std::io::stderr(), "\n[{jid}]+  Stopped");
                    128 + sig
                }
                Ok(WaitStatus::Signaled(sig)) => {
                    if interactive_tty && sig == libc::SIGINT {
                        let _ = writeln!(std::io::stderr());
                    }
                    128 + sig
                }
                Ok(st) => st.exit_code(),
                Err(_) => 1,
            }
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: fork: {e}");
            1
        }
    }
}

/// Helper summarizing a command for job-table display.
pub fn summarize_command(cmd: &Command) -> String {
    match cmd {
        Command::Simple(sc) => sc.words.join(" "),
        Command::Compound { .. } => "compound".to_owned(),
        Command::FuncDef(f) => format!("{}()", f.name),
    }
}
