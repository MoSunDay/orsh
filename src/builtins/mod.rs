//! Full POSIX, Bash 5.2, and Zsh-compat builtin command dispatch registry.

pub mod alias_cmd;
pub mod bind_cmd;
pub mod complete_cmd;
pub mod control;
pub mod core;
pub mod dirstack;
pub mod export_cmd;
pub mod io;
pub mod job_cmd;
pub mod misc;
pub mod read_cmd;
pub mod test_cmd;
pub mod ulimit_cmd;
pub mod vars;

use std::io::Write;

use crate::exec::{eval_str_flow, ExecFlow};
use crate::jobs::JobTable;
use crate::state::var::VarAttrs;
use crate::state::ShellState;

/// Returns true if `name` is a registered shell builtin.
pub fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        ":" | "."
            | "["
            | "alias"
            | "autoload"
            | "bg"
            | "bind"
            | "bindkey"
            | "break"
            | "builtin"
            | "cd"
            | "command"
            | "compdef"
            | "compgen"
            | "complete"
            | "continue"
            | "declare"
            | "dirs"
            | "disown"
            | "echo"
            | "emulate"
            | "eval"
            | "exec"
            | "exit"
            | "export"
            | "false"
            | "fc"
            | "fg"
            | "getopts"
            | "hash"
            | "help"
            | "history"
            | "jobs"
            | "kill"
            | "let"
            | "local"
            | "mapfile"
            | "popd"
            | "print"
            | "printf"
            | "pushd"
            | "pwd"
            | "read"
            | "readarray"
            | "readonly"
            | "return"
            | "set"
            | "setopt"
            | "shift"
            | "shopt"
            | "source"
            | "test"
            | "times"
            | "trap"
            | "true"
            | "type"
            | "typeset"
            | "ulimit"
            | "umask"
            | "unalias"
            | "unset"
            | "unsetopt"
            | "wait"
            | "zle"
            | "zmodload"
            | "zstyle"
    )
}

/// Dispatches `name` if it is a builtin; returns `None` for external commands.
pub fn run_builtin(
    name: &str,
    args: &[String],
    state: &mut ShellState,
    jobs: &mut JobTable,
) -> Option<ExecFlow> {
    let flow = match name {
        "true" | ":" => ExecFlow::Normal(0),
        "false" => ExecFlow::Normal(1),
        "cd" => core::cmd_cd(args, state),
        "pwd" => core::cmd_pwd(args, state),
        "pushd" => dirstack::cmd_pushd(args, state),
        "popd" => dirstack::cmd_popd(args, state),
        "dirs" => dirstack::cmd_dirs(args, state),
        "source" | "." => core::cmd_source(args, state, jobs),
        "exec" => core::cmd_exec(args, state),
        "eval" => {
            let joined = args.join(" ");
            if joined.trim().is_empty() {
                ExecFlow::Normal(0)
            } else {
                eval_str_flow(&joined, state, jobs)
            }
        }
        "exit" => {
            let code = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(state.last_status);
            ExecFlow::Exit(code & 0xFF)
        }
        "return" => {
            let code = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(state.last_status);
            ExecFlow::Return(code & 0xFF)
        }
        "break" => {
            let n = args
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            ExecFlow::Break(n)
        }
        "continue" => {
            let n = args
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            ExecFlow::Continue(n)
        }
        "shift" => {
            let n: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(1);
            let pos = state.positional_mut();
            if n > pos.len() {
                let _ = writeln!(std::io::stderr(), "orsh: shift: shift count out of range");
                ExecFlow::Normal(1)
            } else {
                pos.drain(0..n);
                ExecFlow::Normal(0)
            }
        }
        "export" => export_cmd::cmd_export(args, state),
        "readonly" => vars::cmd_declare(
            args,
            state,
            VarAttrs::from_bits(VarAttrs::READONLY),
            false,
            true,
        ),
        "local" => vars::cmd_declare(args, state, VarAttrs::empty(), true, false),
        "declare" | "typeset" => vars::cmd_declare(args, state, VarAttrs::empty(), false, false),
        "unset" => vars::cmd_unset(args, state),
        "let" => alias_cmd::cmd_let(args, state),
        "alias" => alias_cmd::cmd_alias(args, state),
        "unalias" => alias_cmd::cmd_unalias(args, state),
        "echo" => io::cmd_echo(args, state),
        "printf" => io::cmd_printf(args, state),
        "read" => read_cmd::cmd_read(args, state),
        "mapfile" | "readarray" => read_cmd::cmd_mapfile(args, state, jobs),
        "test" => test_cmd::cmd_test(false, args, state),
        "[" => test_cmd::cmd_test(true, args, state),
        "set" => control::cmd_set(args, state),
        "shopt" => control::cmd_shopt(args, state),
        "trap" => control::cmd_trap(args, state),
        "type" => misc::cmd_type(args, state),
        "command" => misc::cmd_command(args, state, jobs),
        "builtin" => {
            let Some(sub) = args.first() else {
                return Some(ExecFlow::Normal(0));
            };
            run_builtin(sub, &args[1..], state, jobs).unwrap_or_else(|| {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: builtin: {sub}: not a shell builtin"
                );
                ExecFlow::Normal(1)
            })
        }
        "hash" => misc::cmd_hash(args, state),
        "umask" => misc::cmd_umask(args),
        "getopts" => misc::cmd_getopts(args, state),
        "ulimit" => ulimit_cmd::cmd_ulimit(args),
        "times" => {
            let _ = writeln!(std::io::stdout(), "0m0.000s 0m0.000s\n0m0.000s 0m0.000s");
            ExecFlow::Normal(0)
        }
        "help" => {
            let _ = writeln!(std::io::stdout(), "orsh builtins: cd pwd pushd popd dirs echo printf read mapfile declare local export readonly unset let alias unalias test [ set shopt trap type command builtin hash umask getopts jobs fg bg wait kill disown history zle bindkey setopt");
            ExecFlow::Normal(0)
        }
        "jobs" => job_cmd::cmd_jobs(args, jobs),
        "fg" => job_cmd::cmd_fg(args, jobs),
        "bg" => job_cmd::cmd_bg(args, jobs),
        "wait" => job_cmd::cmd_wait(args, state, jobs),
        "kill" => job_cmd::cmd_kill(args, jobs),
        "disown" => job_cmd::cmd_disown(args, jobs),
        "zle" => job_cmd::cmd_zle(args, state),
        "bindkey" => job_cmd::cmd_bindkey(args, state),
        "setopt" => job_cmd::cmd_setopt(args, true, state),
        "unsetopt" => job_cmd::cmd_setopt(args, false, state),
        "print" => job_cmd::cmd_print_zsh(args),
        "history" => crate::history::cmd_history(args, state),
        "complete" => complete_cmd::cmd_complete(args, state),
        "compgen" => complete_cmd::cmd_compgen(args, state, jobs),
        "bind" => bind_cmd::cmd_bind(args, state),
        "fc" | "zstyle" | "emulate" | "autoload" | "compdef" | "zmodload" => ExecFlow::Normal(0),
        _ => return None,
    };
    Some(flow)
}
