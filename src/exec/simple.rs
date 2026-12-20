//! Simple command execution: assignments, word expansion, functions, builtins, `autocd`, and external exec.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use crate::ast::{AssignValue, Assignment, Command, SimpleCommand};
use crate::builtins::run_builtin;
use crate::exec::assign::apply_assignment;
use crate::exec::pipeline::{exec_external_in_place, resolve_command_path, spawn_external_command};
use crate::exec::redir::apply_redirs;
use crate::exec::{eval_command, exec_expand_nosplit, exec_expand_words, ExecFlow};
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::fd::close_fd;

/// Executes a `SimpleCommand`:
/// - Assignment-only commands apply permanently to `state` (with redirections if present).
/// - Commands with words dispatch: function -> builtin -> external command (passing prefix assigns in env).
pub fn eval_simple(
    sc: &SimpleCommand,
    state: &mut ShellState,
    jobs: &mut JobTable,
    in_cond: bool,
) -> ExecFlow {
    let exec_direct = std::mem::take(&mut state.exec_in_place);
    state.line_no = sc.line;
    if !sc.words.is_empty() {
        state.bash_command = sc.words.join(" ");
    }
    if sc.assigns.is_empty()
        && sc.redirs.is_empty()
        && crate::compat::try_intercept_fast_source(&sc.words, state)
    {
        state.last_status = 0;
        return ExecFlow::Normal(0);
    }
    let (words, proc_fds) = match expand_simple_words(&sc.words, state) {
        Ok(res) => res,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };

    if state.options.xtrace && (!words.is_empty() || !sc.assigns.is_empty()) {
        let ps4 = state.get_var_str("PS4").unwrap_or_else(|| "+ ".to_owned());
        let mut line = String::from(&ps4);
        for a in &sc.assigns {
            line.push_str(&a.name);
            line.push_str("=... ");
        }
        line.push_str(&words.join(" "));
        let _ = writeln!(std::io::stderr(), "{line}");
    }

    // Case 1: Pure assignments and/or redirections (no command word).
    if words.is_empty() {
        let prev_status = state.last_status;
        for assign in &sc.assigns {
            if let Err(e) = apply_assignment(assign, state) {
                cleanup_fds(proc_fds);
                let _ = writeln!(std::io::stderr(), "orsh: {e}");
                state.last_status = 1;
                return ExecFlow::Normal(1);
            }
        }
        if !sc.redirs.is_empty() {
            match apply_redirs(&sc.redirs, state, jobs, true) {
                Ok(saved) => saved.restore(state),
                Err(e) => {
                    cleanup_fds(proc_fds);
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    state.last_status = 1;
                    return ExecFlow::Normal(1);
                }
            }
        }
        cleanup_fds(proc_fds);
        // Bash rule: assignment-only status reflects last command substitution, or 0 if none.
        let code = if sc.assigns.iter().any(assign_has_cmd_subst) {
            state.last_status
        } else if sc.assigns.is_empty() {
            0
        } else {
            let _ = prev_status;
            0
        };
        state.last_status = code;
        return ExecFlow::Normal(code);
    }

    if let Some(last) = words.last() {
        state.last_arg = last.clone();
    }

    let cmd_name = words[0].clone();
    let cmd_args = &words[1..];

    // Expand temporary prefix assignments (`FOO=1 cmd ...`).
    let mut temp_env = Vec::with_capacity(sc.assigns.len());
    for assign in &sc.assigns {
        if let AssignValue::Scalar(ref rhs) = assign.value {
            let mut val = match exec_expand_nosplit(rhs, state) {
                Ok(v) => v,
                Err(e) => {
                    cleanup_fds(proc_fds);
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    state.last_status = 1;
                    return ExecFlow::Normal(1);
                }
            };
            if assign.append {
                let mut cur = state.get_var_str(&assign.name).unwrap_or_default();
                cur.push_str(&val);
                val = cur;
            }
            temp_env.push((assign.name.clone(), val));
        }
    }

    // Expand runtime alias if `expand_aliases` was enabled dynamically (e.g. earlier in same script)
    // and the original command word was an unquoted bare identifier.
    if state.options.expand_aliases
        && sc
            .words
            .first()
            .is_some_and(|raw| raw == &cmd_name && !raw.contains(['\'', '"', '\\']))
    {
        if let Some(alias_val) = state.aliases.get(&cmd_name).cloned() {
            let rest_quoted: Vec<String> = cmd_args
                .iter()
                .map(|a| crate::expand::split::shell_quote(a))
                .collect();
            let full_cmd = if rest_quoted.is_empty() {
                alias_val
            } else {
                format!("{alias_val} {}", rest_quoted.join(" "))
            };
            let saved_expand = state.options.expand_aliases;
            state.options.expand_aliases = false;
            let flow = crate::exec::eval_str_flow(&full_cmd, state, jobs);
            state.options.expand_aliases = saved_expand;
            cleanup_fds(proc_fds);
            return flow;
        }
    }

    // Dispatch order: 1. Shell function -> 2. Builtin -> 3. autocd -> 4. External command.
    if let Some(func_body) = state.functions.get(&cmd_name).cloned() {
        let flow = run_function(
            &cmd_name, &func_body, cmd_args, &temp_env, &sc.redirs, state, jobs, in_cond,
        );
        cleanup_fds(proc_fds);
        return flow;
    }

    if crate::builtins::is_builtin(&cmd_name) {
        let saved_err = if in_cond && matches!(cmd_name.as_str(), "eval" | "source" | ".") {
            let prev = state.options.errexit;
            state.options.errexit = false;
            Some(prev)
        } else {
            None
        };
        let flow = run_builtin_with_env(&cmd_name, cmd_args, &temp_env, &sc.redirs, state, jobs);
        if let Some(prev) = saved_err {
            state.options.errexit = prev;
        }
        cleanup_fds(proc_fds);
        return flow;
    }

    // Zsh/Bash `autocd` convenience when interactive and single word is a directory.
    if state.options.autocd && cmd_args.is_empty() && Path::new(&cmd_name).is_dir() {
        let cd_args = vec![cmd_name];
        let flow = run_builtin_with_env("cd", &cd_args, &temp_env, &sc.redirs, state, jobs);
        cleanup_fds(proc_fds);
        return flow;
    }

    let code = match resolve_command_path(&cmd_name, state) {
        Ok(path) => {
            if exec_direct && proc_fds.is_empty() {
                exec_external_in_place(&path, &words, &temp_env, &sc.redirs, state, jobs);
            }
            spawn_external_command(&path, &words, &temp_env, &sc.redirs, state, jobs)
        }
        Err((err_code, msg)) => {
            let _ = writeln!(std::io::stderr(), "{msg}");
            err_code
        }
    };
    cleanup_fds(proc_fds);
    state.last_status = code;
    ExecFlow::Normal(code)
}

#[allow(clippy::too_many_arguments)]
fn run_function(
    name: &str,
    body: &Arc<Command>,
    args: &[String],
    temp_env: &[(String, String)],
    redirs: &[crate::ast::Redir],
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
    let saved_getopts_off = state.getopts_char_off;
    state.scopes.push_frame();
    for (k, v) in temp_env {
        let _ = state.scopes.set_local(
            k,
            Some(crate::state::var::VarValue::Scalar(v.clone())),
            crate::state::var::VarAttrs::from_bits(crate::state::var::VarAttrs::EXPORTED),
        );
    }
    state.positional_stack.push(args.to_vec());
    state.func_names.push(name.to_owned());
    state.bash_lineno.push(state.line_no);
    state.saved_local_opts.push(None);
    let src_top = state.bash_source.last().cloned().unwrap_or_default();
    state.bash_source.push(src_top);

    let flow = eval_command(body, state, jobs, in_cond);

    state.bash_source.pop();
    if let Some(Some(prev_opts)) = state.saved_local_opts.pop() {
        state.options = prev_opts;
    }
    state.bash_lineno.pop();
    state.func_names.pop();
    state.positional_stack.pop();
    let optind_was_local = state.scopes.is_local_in_top_frame("OPTIND");
    state.scopes.pop_frame();
    if optind_was_local {
        state.getopts_char_off = saved_getopts_off;
    }
    saved.restore(state);

    match flow {
        ExecFlow::Return(c) => {
            state.last_status = c;
            ExecFlow::Normal(c)
        }
        other => other,
    }
}

fn run_builtin_with_env(
    name: &str,
    args: &[String],
    temp_env: &[(String, String)],
    redirs: &[crate::ast::Redir],
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> ExecFlow {
    // POSIX/Bash: `exec` redirections persist for the shell process (must not be restored).
    let save_redirs = name != "exec";
    let saved = match apply_redirs(redirs, state, jobs, save_redirs) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            state.last_status = 1;
            return ExecFlow::Normal(1);
        }
    };
    let pushed_env = !temp_env.is_empty();
    if pushed_env {
        state.scopes.push_frame();
        for (k, v) in temp_env {
            let _ = state.scopes.set_local(
                k,
                Some(crate::state::var::VarValue::Scalar(v.clone())),
                crate::state::var::VarAttrs::from_bits(crate::state::var::VarAttrs::EXPORTED),
            );
        }
    }

    let flow = run_builtin(name, args, state, jobs).unwrap_or(ExecFlow::Normal(127));

    if pushed_env {
        state.scopes.pop_frame();
    }
    saved.restore(state);

    if let ExecFlow::Normal(c) = flow {
        state.last_status = c;
    }
    flow
}

fn expand_simple_words(
    raw_words: &[String],
    state: &mut ShellState,
) -> Result<(Vec<String>, Vec<i32>), String> {
    let is_decl = raw_words.first().is_some_and(|w| {
        matches!(
            w.as_str(),
            "declare" | "typeset" | "local" | "export" | "readonly"
        )
    });
    if !is_decl {
        return exec_expand_words(raw_words, state);
    }
    let mut out = Vec::with_capacity(raw_words.len());
    let mut all_fds = Vec::new();
    for (idx, w) in raw_words.iter().enumerate() {
        if idx > 0 && w.ends_with(')') && (w.contains("=(") || w.contains("+=(")) {
            // Keep inline array literal `name=(...)` intact without IFS-splitting its wrapper.
            out.push(exec_expand_nosplit(w, state)?);
        } else {
            let (ws, fds) = exec_expand_words(std::slice::from_ref(w), state)?;
            out.extend(ws);
            all_fds.extend(fds);
        }
    }
    Ok((out, all_fds))
}

fn assign_has_cmd_subst(a: &Assignment) -> bool {
    match &a.value {
        AssignValue::Scalar(s) => s.contains("$(") || s.contains('`'),
        AssignValue::Array(_) | AssignValue::Invalid(_) => false,
    }
}

fn cleanup_fds(fds: Vec<i32>) {
    for fd in fds {
        close_fd(fd);
    }
}
