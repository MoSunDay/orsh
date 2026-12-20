//! Top-level AST execution engine: lists, `&&`/`||`, background jobs, and signal/exit traps.

pub mod assign;
pub mod compound;
pub mod cond_eval;
pub mod coproc;
pub mod fast_arith;
pub mod fast_arith_parse;
pub mod fast_loop;
pub mod fast_loop_exec;
pub mod pipeline;
pub mod redir;
pub mod simple;
pub mod subst;

use std::io::Write;
use std::sync::Arc;

use crate::ast::{AndOrList, Command, LogicOp, Program};
use crate::exec::compound::eval_compound;
use crate::exec::pipeline::{eval_pipeline, summarize_command};
use crate::exec::simple::eval_simple;
use crate::jobs::{JobStatus, JobTable};
use crate::parser::{parse_str_eof, parse_str_with_aliases_eof};
use crate::state::ShellState;
use crate::sys::proc::{exit_raw, fork_process, get_pid, set_pgid, ForkResult};
use crate::sys::signal::{peek_sigint, reset_child_signals, signal_name, take_pending_signal_mask};

pub use subst::{
    exec_expand_heredoc, exec_expand_nosplit, exec_expand_nosplit_keep_fds, exec_expand_pattern,
    exec_expand_words,
};

/// Control-flow signal returned by AST evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecFlow {
    Normal(i32),
    Break(usize),
    Continue(usize),
    Return(i32),
    Exit(i32),
}

impl ExecFlow {
    pub fn code(self) -> i32 {
        match self {
            ExecFlow::Normal(c) | ExecFlow::Return(c) | ExecFlow::Exit(c) => c,
            ExecFlow::Break(_) | ExecFlow::Continue(_) => 0,
        }
    }
}

/// Parses and executes a shell command string, returning its exit code.
pub fn eval_str(src: &str, state: &mut ShellState, jobs: &mut JobTable) -> i32 {
    let flow = eval_str_flow(src, state, jobs);
    if let ExecFlow::Exit(c) = flow {
        state.exiting = Some(c);
        state.last_status = c;
        return c;
    }
    flow.code()
}

/// Parses and executes a shell command string, preserving `Return`/`Break`/`Continue`/`Exit` flow.
pub fn eval_str_flow(src: &str, state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let parsed = if state.options.expand_aliases {
        parse_str_with_aliases_eof(src, &state.aliases)
    } else {
        parse_str_eof(src)
    };
    match parsed {
        Ok(prog) => eval_program(&prog, state, jobs),
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            state.last_status = 2;
            ExecFlow::Normal(2)
        }
    }
}

/// Evaluates a parsed `Program` sequentially.
pub fn eval_program(prog: &Program, state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    eval_program_with_cond(prog, state, jobs, false)
}

pub(crate) fn eval_program_with_cond(
    prog: &Program,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    if state.options.noexec {
        return ExecFlow::Normal(0);
    }
    let mut last = state.last_status;
    for item in &prog.items {
        if peek_sigint() {
            run_pending_traps(state, jobs);
            state.last_status = 130;
            return ExecFlow::Normal(130);
        }
        if item.background {
            let code = launch_background(&item.list, state, jobs);
            last = code;
            state.last_status = code;
            continue;
        }
        let (flow, may_errexit) = eval_and_or(&item.list, state, jobs, in_cond);
        run_pending_traps(state, jobs);
        match flow {
            ExecFlow::Normal(c) => {
                last = c;
                if c != 0 && !in_cond && may_errexit {
                    if let Some(err_trap) = state.traps.get("ERR").cloned() {
                        let _ = eval_str(&err_trap, state, jobs);
                    }
                    if state.options.errexit {
                        return ExecFlow::Exit(c);
                    }
                }
            }
            other => return other,
        }
    }
    ExecFlow::Normal(last)
}

fn eval_and_or(
    list: &AndOrList,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> (ExecFlow, bool) {
    let has_rest = !list.rest.is_empty();
    let mut flow = eval_pipeline(&list.first, state, jobs, in_cond || has_rest);
    let mut last_negated = list.first.negated;
    let mut ran_final = !has_rest;
    let mut code = match flow {
        ExecFlow::Normal(c) => c,
        other => return (other, false),
    };

    for (idx, (op, pipe)) in list.rest.iter().enumerate() {
        let is_last = idx + 1 == list.rest.len();
        let should_run = match op {
            LogicOp::And => code == 0,
            LogicOp::Or => code != 0,
        };
        if !should_run {
            if is_last {
                ran_final = false;
            }
            continue;
        }
        flow = eval_pipeline(pipe, state, jobs, in_cond || !is_last);
        last_negated = pipe.negated;
        if is_last {
            ran_final = true;
        }
        match flow {
            ExecFlow::Normal(c) => code = c,
            other => return (other, false),
        }
    }
    // POSIX/Bash errexit rule: only the final executed pipeline of an `&&`/`||` list
    // (when not negated with `!`) may trigger `set -e` / `ERR` trap.
    (ExecFlow::Normal(code), ran_final && !last_negated)
}

pub(crate) fn eval_command(
    cmd: &Command,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    match cmd {
        Command::Simple(sc) => eval_simple(sc, state, jobs, in_cond),
        Command::Compound { body, redirs, line } => {
            state.line_no = *line;
            eval_compound(body, redirs, state, jobs, in_cond)
        }
        Command::FuncDef(fd) => {
            state
                .functions
                .insert(fd.name.clone(), Arc::new((*fd.body).clone()));
            state.last_status = 0;
            ExecFlow::Normal(0)
        }
    }
}

fn launch_background(list: &AndOrList, state: &mut ShellState, jobs: &mut JobTable) -> i32 {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let devnull_stdin = !state.options.monitor && state.stdin_redir_depth == 0;
    match fork_process() {
        Ok(ForkResult::Child) => {
            let pid = get_pid();
            let _ = set_pgid(pid, pid);
            reset_child_signals();
            state.close_saved_redir_fds();
            state.in_subshell = true;
            state.options.interactive = false;
            state.options.monitor = false;
            if devnull_stdin {
                if let Ok(fd) = crate::sys::fd::open_file("/dev/null", libc::O_RDONLY, 0) {
                    let _ = crate::sys::fd::dup2_fd(fd, 0);
                    crate::sys::fd::close_fd(fd);
                }
            }
            if can_tail_exec_list(list, state) {
                state.exec_in_place = true;
            }
            let code = eval_and_or(list, state, jobs, false).0.code();
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            exit_raw(code);
        }
        Ok(ForkResult::Parent(pid)) => {
            let _ = set_pgid(pid, pid);
            state.last_bg_pid = Some(pid);
            let desc = list
                .first
                .segments
                .first()
                .map(|s| summarize_command(&s.command))
                .unwrap_or_else(|| "job".to_owned());
            let jid = jobs.add_job(pid, vec![pid], desc, JobStatus::Running);
            if state.options.interactive {
                let _ = writeln!(std::io::stderr(), "[{jid}] {pid}");
            }
            0
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: fork: {e}");
            1
        }
    }
}

pub(crate) fn can_tail_exec_list(list: &AndOrList, state: &ShellState) -> bool {
    list.rest.is_empty()
        && !list.first.negated
        && !list.first.timed
        && list.first.segments.len() == 1
        && matches!(list.first.segments[0].command, Command::Simple(_))
        && !state.traps.contains_key("EXIT")
}

/// Runs any queued signal traps observed by the atomic signal handler.
pub fn run_pending_traps(state: &mut ShellState, jobs: &mut JobTable) {
    let mask = take_pending_signal_mask();
    if mask == 0 || state.traps.is_empty() {
        return;
    }
    for sig in 1..64 {
        if (mask & (1u64 << sig)) != 0 {
            if let Some(name) = signal_name(sig) {
                if let Some(action) = state.traps.get(name).cloned() {
                    let saved_status = state.last_status;
                    let _ = eval_str(&action, state, jobs);
                    state.last_status = saved_status;
                }
            }
        }
    }
}

/// Runs the `EXIT` trap once on shell exit.
pub fn run_exit_trap(state: &mut ShellState, jobs: &mut JobTable) {
    if let Some(action) = state.traps.remove("EXIT") {
        let saved = state.last_status;
        let _ = eval_str(&action, state, jobs);
        state.last_status = saved;
    }
}
