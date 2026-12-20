//! Bash `coproc [NAME] command` execution: bidirectional pipes, `NAME[0]`/`NAME[1]`, and `NAME_PID`.

use std::io::Write;

use crate::ast::{Command, Program};
use crate::exec::{eval_command, eval_program_with_cond, ExecFlow};
use crate::jobs::{JobStatus, JobTable};
use crate::state::ShellState;
use crate::sys::fd::{close_fd, create_pipe_cloexec, dup2_fd, dup_above};
use crate::sys::proc::{exit_raw, fork_process, get_pid, set_pgid, waitpid_blocking, ForkResult};
use crate::sys::signal::reset_child_signals;

/// Executes `( prog )` inside a forked subshell process with tail-exec optimization.
pub fn eval_subshell(prog: &Program, state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    match fork_process() {
        Ok(ForkResult::Child) => {
            reset_child_signals();
            state.close_saved_redir_fds();
            state.in_subshell = true;
            state.subshell_level = state.subshell_level.saturating_add(1);
            state.options.interactive = false;
            state.options.monitor = false;
            if prog.items.len() == 1
                && !prog.items[0].background
                && crate::exec::can_tail_exec_list(&prog.items[0].list, state)
            {
                state.exec_in_place = true;
            }
            let code = match eval_program_with_cond(prog, state, jobs, false) {
                ExecFlow::Normal(c) | ExecFlow::Return(c) | ExecFlow::Exit(c) => c,
                ExecFlow::Break(_) | ExecFlow::Continue(_) => 0,
            };
            crate::exec::run_exit_trap(state, jobs);
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            exit_raw(code);
        }
        Ok(ForkResult::Parent(pid)) => {
            let code = waitpid_blocking(pid, false)
                .map(|st| st.exit_code())
                .unwrap_or(1);
            state.last_status = code;
            ExecFlow::Normal(code)
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: fork: {e}");
            state.last_status = 1;
            ExecFlow::Normal(1)
        }
    }
}

/// Launches `coproc NAME command`, setting `NAME=(read_fd write_fd)` and `NAME_PID`.
pub fn eval_coproc(
    name: &str,
    command: &Command,
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> ExecFlow {
    let (to_child_r, to_child_w) = match create_pipe_cloexec() {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: coproc: pipe: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };
    let (from_child_r, from_child_w) = match create_pipe_cloexec() {
        Ok(p) => p,
        Err(e) => {
            close_fd(to_child_r);
            close_fd(to_child_w);
            let _ = writeln!(std::io::stderr(), "orsh: coproc: pipe: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };

    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    match fork_process() {
        Ok(ForkResult::Child) => {
            let pid = get_pid();
            let _ = set_pgid(pid, pid);
            reset_child_signals();
            state.close_saved_redir_fds();
            close_fd(to_child_w);
            close_fd(from_child_r);
            let _ = dup2_fd(to_child_r, 0);
            let _ = dup2_fd(from_child_w, 1);
            close_fd(to_child_r);
            close_fd(from_child_w);
            state.in_subshell = true;
            state.subshell_level = state.subshell_level.saturating_add(1);
            state.options.interactive = false;
            state.options.monitor = false;
            if matches!(command, Command::Simple(_)) && !state.traps.contains_key("EXIT") {
                state.exec_in_place = true;
            }
            let code = eval_command(command, state, jobs, false).code();
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            exit_raw(code);
        }
        Ok(ForkResult::Parent(pid)) => {
            close_fd(to_child_r);
            close_fd(from_child_w);
            let _ = set_pgid(pid, pid);

            let r_fd = dup_above(from_child_r, 50)
                .or_else(|_| dup_above(from_child_r, 10))
                .unwrap_or(from_child_r);
            if r_fd != from_child_r {
                close_fd(from_child_r);
            }
            let w_fd = dup_above(to_child_w, 50)
                .or_else(|_| dup_above(to_child_w, 10))
                .unwrap_or(to_child_w);
            if w_fd != to_child_w {
                close_fd(to_child_w);
            }

            let items = vec![(Some(0), r_fd.to_string()), (Some(1), w_fd.to_string())];
            let _ = state
                .scopes
                .set_indexed_array(name, items, false, state.options.allexport);
            let _ = state.set_var(&format!("{name}_PID"), pid.to_string());
            state.last_bg_pid = Some(pid);
            jobs.add_job(pid, vec![pid], format!("coproc {name}"), JobStatus::Running);
            state.last_status = 0;
            ExecFlow::Normal(0)
        }
        Err(e) => {
            close_fd(to_child_r);
            close_fd(to_child_w);
            close_fd(from_child_r);
            close_fd(from_child_w);
            let _ = writeln!(std::io::stderr(), "orsh: coproc: fork: {e}");
            state.last_status = 1;
            ExecFlow::Normal(1)
        }
    }
}
