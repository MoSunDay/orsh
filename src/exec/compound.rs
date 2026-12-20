//! Execution of compound shell commands (`if`, `for`, `for ((;;))`, `while`, `until`, `case`,
//! `{ ...; }`, `( ... )`, `(( ... ))`, `[[ ... ]]`).

use std::io::Write;

use crate::arith::eval_arith;
use crate::ast::{CaseTerm, CompoundCommand, Redir};
use crate::exec::cond_eval::eval_cond_expr;
use crate::exec::fast_loop::{try_fast_cfor, try_fast_while_until};
use crate::exec::redir::apply_redirs;
use crate::exec::{
    eval_program_with_cond, exec_expand_nosplit, exec_expand_pattern, exec_expand_words, ExecFlow,
};
use crate::expand::glob::glob_match;
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::fd::close_fd;
use crate::sys::proc::{exit_raw, fork_process, waitpid_blocking, ForkResult};
use crate::sys::signal::{peek_sigint, reset_child_signals};

pub fn eval_compound(
    body: &CompoundCommand,
    redirs: &[Redir],
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    let saved = match apply_redirs(redirs, state, jobs, true) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };

    let flow = eval_compound_body(body, state, jobs, in_cond);
    saved.restore();
    flow
}

fn eval_compound_body(
    body: &CompoundCommand,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    match body {
        CompoundCommand::BraceGroup(prog) => eval_program_with_cond(prog, state, jobs, in_cond),
        CompoundCommand::Subshell(prog) => eval_subshell(prog, state, jobs),
        CompoundCommand::ArithCmd(expr) => {
            let res = exec_expand_nosplit(expr, state).and_then(|s| eval_arith(&s, state));
            let code = match res {
                Ok(v) => i32::from(v == 0),
                Err(e) => {
                    let _ = writeln!(std::io::stderr(), "orsh: (( {expr} )): {e}");
                    1
                }
            };
            state.last_status = code;
            ExecFlow::Normal(code)
        }
        CompoundCommand::CondCmd(cond) => {
            let code = match eval_cond_expr(cond, state, jobs) {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(e) => {
                    let _ = writeln!(std::io::stderr(), "orsh: [[ ... ]]: {e}");
                    2
                }
            };
            state.last_status = code;
            ExecFlow::Normal(code)
        }
        CompoundCommand::If {
            branches,
            else_branch,
        } => {
            for (cond, then_body) in branches {
                let cf = eval_program_with_cond(cond, state, jobs, true);
                match cf {
                    ExecFlow::Normal(0) => {
                        return eval_program_with_cond(then_body, state, jobs, in_cond);
                    }
                    ExecFlow::Normal(_) => {}
                    other => return other,
                }
            }
            if let Some(eb) = else_branch {
                eval_program_with_cond(eb, state, jobs, in_cond)
            } else {
                state.last_status = 0;
                ExecFlow::Normal(0)
            }
        }
        CompoundCommand::For { var, words, body } => {
            let items = match words {
                Some(ws) => match exec_expand_words(ws, state) {
                    Ok((v, fds)) => {
                        for fd in fds {
                            close_fd(fd);
                        }
                        v
                    }
                    Err(e) => {
                        let _ = writeln!(std::io::stderr(), "orsh: {e}");
                        state.last_status = 1;
                        return ExecFlow::Normal(1);
                    }
                },
                None => state.positional().to_vec(),
            };

            let mut last = 0;
            state.loop_depth += 1;
            for item in items {
                if peek_sigint() {
                    last = 130;
                    break;
                }
                if let Err(e) = state.set_var(var, item) {
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    state.loop_depth -= 1;
                    state.last_status = 1;
                    return ExecFlow::Normal(1);
                }
                match eval_program_with_cond(body, state, jobs, in_cond) {
                    ExecFlow::Normal(c) => last = c,
                    ExecFlow::Break(n) => {
                        state.loop_depth -= 1;
                        return if n > 1 {
                            ExecFlow::Break(n - 1)
                        } else {
                            state.last_status = 0;
                            ExecFlow::Normal(0)
                        };
                    }
                    ExecFlow::Continue(n) => {
                        if n > 1 {
                            state.loop_depth -= 1;
                            return ExecFlow::Continue(n - 1);
                        }
                        continue;
                    }
                    other => {
                        state.loop_depth -= 1;
                        return other;
                    }
                }
            }
            state.loop_depth -= 1;
            state.last_status = last;
            ExecFlow::Normal(last)
        }
        CompoundCommand::CFor {
            init,
            cond,
            step,
            body,
        } => eval_cfor(init, cond, step, body, state, jobs, in_cond),
        CompoundCommand::While { cond, body } => {
            eval_while_until(cond, body, false, state, jobs, in_cond)
        }
        CompoundCommand::Until { cond, body } => {
            eval_while_until(cond, body, true, state, jobs, in_cond)
        }
        CompoundCommand::Case { word, arms } => eval_case(word, arms, state, jobs, in_cond),
    }
}

fn eval_subshell(
    prog: &crate::ast::Program,
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> ExecFlow {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    match fork_process() {
        Ok(ForkResult::Child) => {
            reset_child_signals();
            state.in_subshell = true;
            state.subshell_level = state.subshell_level.saturating_add(1);
            state.options.interactive = false;
            state.options.monitor = false;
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

fn eval_cfor(
    init: &str,
    cond: &str,
    step: &str,
    body: &crate::ast::Program,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    if let Some(f) = try_fast_cfor(init, cond, step, body, state) {
        return f;
    }
    if !init.is_empty() {
        let res = exec_expand_nosplit(init, state).and_then(|s| eval_arith(&s, state));
        if let Err(e) = res {
            let _ = writeln!(std::io::stderr(), "orsh: for (( {init} )): {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    }
    let mut last = 0;
    state.loop_depth += 1;
    loop {
        if peek_sigint() {
            last = 130;
            break;
        }
        if !cond.is_empty() {
            match exec_expand_nosplit(cond, state).and_then(|s| eval_arith(&s, state)) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    let _ = writeln!(std::io::stderr(), "orsh: for (( {cond} )): {e}");
                    state.loop_depth -= 1;
                    state.last_status = 1;
                    return ExecFlow::Normal(1);
                }
            }
        }
        match eval_program_with_cond(body, state, jobs, in_cond) {
            ExecFlow::Normal(c) => last = c,
            ExecFlow::Break(n) => {
                state.loop_depth -= 1;
                return if n > 1 {
                    ExecFlow::Break(n - 1)
                } else {
                    state.last_status = 0;
                    ExecFlow::Normal(0)
                };
            }
            ExecFlow::Continue(n) => {
                if n > 1 {
                    state.loop_depth -= 1;
                    return ExecFlow::Continue(n - 1);
                }
            }
            other => {
                state.loop_depth -= 1;
                return other;
            }
        }
        if !step.is_empty() {
            if let Err(e) = exec_expand_nosplit(step, state).and_then(|s| eval_arith(&s, state)) {
                let _ = writeln!(std::io::stderr(), "orsh: for (( {step} )): {e}");
                state.loop_depth -= 1;
                state.last_status = 1;
                return ExecFlow::Normal(1);
            }
        }
    }
    state.loop_depth -= 1;
    state.last_status = last;
    ExecFlow::Normal(last)
}

fn eval_while_until(
    cond: &crate::ast::Program,
    body: &crate::ast::Program,
    is_until: bool,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    if let Some(f) = try_fast_while_until(cond, body, is_until, state) {
        return f;
    }
    let mut last = 0;
    state.loop_depth += 1;
    loop {
        if peek_sigint() {
            last = 130;
            break;
        }
        let cond_code = match eval_program_with_cond(cond, state, jobs, true) {
            ExecFlow::Normal(c) => c,
            other => {
                state.loop_depth -= 1;
                return other;
            }
        };
        let keep_going = if is_until {
            cond_code != 0
        } else {
            cond_code == 0
        };
        if !keep_going {
            break;
        }
        match eval_program_with_cond(body, state, jobs, in_cond) {
            ExecFlow::Normal(c) => last = c,
            ExecFlow::Break(n) => {
                state.loop_depth -= 1;
                return if n > 1 {
                    ExecFlow::Break(n - 1)
                } else {
                    state.last_status = 0;
                    ExecFlow::Normal(0)
                };
            }
            ExecFlow::Continue(n) => {
                if n > 1 {
                    state.loop_depth -= 1;
                    return ExecFlow::Continue(n - 1);
                }
            }
            other => {
                state.loop_depth -= 1;
                return other;
            }
        }
    }
    state.loop_depth -= 1;
    state.last_status = last;
    ExecFlow::Normal(last)
}

fn eval_case(
    word: &str,
    arms: &[crate::ast::CaseArm],
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    let val = match exec_expand_nosplit(word, state) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };
    let mut last = 0;
    let mut fallthrough = false;

    for arm in arms {
        let mut matched = fallthrough;
        if !matched {
            for pat_raw in &arm.patterns {
                let pat = match exec_expand_pattern(pat_raw, state) {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = writeln!(std::io::stderr(), "orsh: {e}");
                        state.last_status = 1;
                        return ExecFlow::Normal(1);
                    }
                };
                if glob_match(&pat, &val, state.options.nocasematch, state.options.extglob) {
                    matched = true;
                    break;
                }
            }
        }

        if matched {
            fallthrough = false;
            match eval_program_with_cond(&arm.body, state, jobs, in_cond) {
                ExecFlow::Normal(c) => last = c,
                other => return other,
            }
            match arm.term {
                CaseTerm::Break => break,
                CaseTerm::Fallthrough => fallthrough = true,
                CaseTerm::Continue => {}
            }
        }
    }
    state.last_status = last;
    ExecFlow::Normal(last)
}
