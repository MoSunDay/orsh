//! Shell introspection and POSIX utility builtins (`type`, `command`, `hash`, `umask`, `getopts`).

use std::io::Write;

use crate::builtins::{is_builtin, run_builtin};
use crate::exec::pipeline::{resolve_command_path, spawn_external_command};
use crate::exec::ExecFlow;
use crate::expand::split::shell_quote;
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::{get_umask, set_umask};

pub fn cmd_type(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut only_type = false;
    let mut only_path = false;
    let mut all = false;
    let mut idx = 0;
    while idx < args.len() && args[idx].starts_with('-') {
        if args[idx] == "--" {
            idx += 1;
            break;
        }
        for c in args[idx][1..].chars() {
            match c {
                't' => only_type = true,
                'p' | 'P' => only_path = true,
                'a' => all = true,
                _ => {}
            }
        }
        idx += 1;
    }

    let mut status = 0;
    let mut out = std::io::stdout().lock();
    for name in &args[idx..] {
        let mut found = false;
        if !only_path {
            if let Some(val) = state.aliases.get(name) {
                found = true;
                if only_type {
                    let _ = writeln!(out, "alias");
                } else {
                    let _ = writeln!(out, "{name} is aliased to `{val}'");
                }
                if !all {
                    continue;
                }
            }
            if is_keyword(name) {
                found = true;
                if only_type {
                    let _ = writeln!(out, "keyword");
                } else {
                    let _ = writeln!(out, "{name} is a shell keyword");
                }
                if !all {
                    continue;
                }
            }
            if let Some(body) = state.functions.get(name) {
                found = true;
                if only_type {
                    let _ = writeln!(out, "function");
                } else {
                    let _ = writeln!(out, "{name} is a function");
                    let _ = writeln!(out, "{}", crate::ast::fmt::format_func_def(name, body));
                }
                if !all {
                    continue;
                }
            }
            if is_builtin(name) {
                found = true;
                if only_type {
                    let _ = writeln!(out, "builtin");
                } else {
                    let _ = writeln!(out, "{name} is a shell builtin");
                }
                if !all {
                    continue;
                }
            }
        }
        if let Ok(path) = resolve_command_path(name, state) {
            found = true;
            if only_type {
                let _ = writeln!(out, "file");
            } else if only_path {
                let _ = writeln!(out, "{path}");
            } else {
                let _ = writeln!(out, "{name} is {path}");
            }
        }
        if !found {
            if !only_type && !only_path {
                let _ = writeln!(std::io::stderr(), "orsh: type: {name}: not found");
            }
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

pub fn cmd_command(args: &[String], state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let mut query_v = false;
    let mut query_big_v = false;
    let mut idx = 0;
    while idx < args.len() && args[idx].starts_with('-') {
        if args[idx] == "--" {
            idx += 1;
            break;
        }
        for c in args[idx][1..].chars() {
            match c {
                'v' => query_v = true,
                'V' => query_big_v = true,
                'p' => {}
                _ => {}
            }
        }
        idx += 1;
    }
    if query_big_v {
        return cmd_type(&args[idx..], state);
    }
    if query_v {
        let mut status = 0;
        let mut out = std::io::stdout().lock();
        for name in &args[idx..] {
            if state.aliases.contains_key(name) {
                let _ = writeln!(out, "alias {name}={}", shell_quote(&state.aliases[name]));
            } else if is_builtin(name) || is_keyword(name) || state.functions.contains_key(name) {
                let _ = writeln!(out, "{name}");
            } else if let Ok(p) = resolve_command_path(name, state) {
                let _ = writeln!(out, "{p}");
            } else {
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }
    let Some(cmd) = args.get(idx) else {
        return ExecFlow::Normal(0);
    };
    let rest = &args[idx + 1..];
    if let Some(flow) = run_builtin(cmd, rest, state, jobs) {
        return flow;
    }
    let code = match resolve_command_path(cmd, state) {
        Ok(path) => spawn_external_command(&path, &args[idx..], &[], &[], state, jobs),
        Err((c, msg)) => {
            let _ = writeln!(std::io::stderr(), "{msg}");
            c
        }
    };
    ExecFlow::Normal(code)
}

pub fn cmd_hash(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        let mut out = std::io::stdout().lock();
        for (k, v) in &state.cmd_hash {
            let _ = writeln!(out, "{k}\t{v}");
        }
        return ExecFlow::Normal(0);
    }
    if args[0] == "-r" {
        state.cmd_hash.clear();
        return ExecFlow::Normal(0);
    }
    if args[0] == "-d" {
        for name in &args[1..] {
            state.cmd_hash.remove(name);
        }
        return ExecFlow::Normal(0);
    }
    let mut status = 0;
    for name in args {
        if let Err((_, msg)) = resolve_command_path(name, state) {
            let _ = writeln!(std::io::stderr(), "{msg}");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

pub fn cmd_umask(args: &[String]) -> ExecFlow {
    if args.is_empty() || args[0] == "-p" {
        let cur = get_umask();
        let _ = writeln!(std::io::stdout(), "{cur:04o}");
        return ExecFlow::Normal(0);
    }
    if args[0] == "-S" {
        let cur = get_umask();
        let p = |shift: u32| {
            let bits = ((!cur) >> shift) & 7;
            format!(
                "{}{}{}",
                if bits & 4 != 0 { "r" } else { "" },
                if bits & 2 != 0 { "w" } else { "" },
                if bits & 1 != 0 { "x" } else { "" }
            )
        };
        let _ = writeln!(std::io::stdout(), "u={},g={},o={}", p(6), p(3), p(0));
        return ExecFlow::Normal(0);
    }
    if let Ok(mask) = libc::mode_t::from_str_radix(args[0].trim(), 8) {
        set_umask(mask & 0o777);
        ExecFlow::Normal(0)
    } else {
        let _ = writeln!(
            std::io::stderr(),
            "orsh: umask: {}: invalid octal mask",
            args[0]
        );
        ExecFlow::Normal(1)
    }
}

pub fn cmd_getopts(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.len() < 2 {
        let _ = writeln!(
            std::io::stderr(),
            "orsh: getopts: usage: getopts optstring name [args]"
        );
        return ExecFlow::Normal(2);
    }
    let optstr = &args[0];
    let varname = &args[1];
    let silent = optstr.starts_with(':');
    let spec = optstr.strip_prefix(':').unwrap_or(optstr);
    let target_args: Vec<String> = if args.len() > 2 {
        args[2..].to_vec()
    } else {
        state.positional().to_vec()
    };

    let optind: usize = state
        .get_var_str("OPTIND")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let arg_idx = optind - 1;
    let Some(cur_arg) = target_args.get(arg_idx) else {
        let _ = state.set_var(varname, "?".to_owned());
        let _ = state.scopes.unset_var("OPTARG");
        return ExecFlow::Normal(1);
    };
    if !cur_arg.starts_with('-') || cur_arg == "-" || cur_arg == "--" {
        if cur_arg == "--" {
            let _ = state.set_var("OPTIND", (optind + 1).to_string());
        }
        let _ = state.set_var(varname, "?".to_owned());
        let _ = state.scopes.unset_var("OPTARG");
        return ExecFlow::Normal(1);
    }

    let chars: Vec<char> = cur_arg[1..].chars().collect();
    let ch_off = state.getopts_char_off;
    let Some(&opt_ch) = chars.get(ch_off) else {
        let _ = state.set_var("OPTIND", (optind + 1).to_string());
        state.getopts_char_off = 0;
        let _ = state.set_var(varname, "?".to_owned());
        return ExecFlow::Normal(1);
    };

    let Some(sp) = spec.find(opt_ch) else {
        advance_optind(state, optind, ch_off + 1, chars.len());
        let _ = state.set_var(varname, "?".to_owned());
        if silent {
            let _ = state.set_var("OPTARG", opt_ch.to_string());
        } else {
            let _ = writeln!(std::io::stderr(), "orsh: illegal option -- {opt_ch}");
            let _ = state.scopes.unset_var("OPTARG");
        }
        return ExecFlow::Normal(0);
    };

    let takes_arg = spec.as_bytes().get(sp + opt_ch.len_utf8()) == Some(&b':');
    if takes_arg {
        if ch_off + 1 < chars.len() {
            let rest: String = chars[ch_off + 1..].iter().collect();
            let _ = state.set_var("OPTARG", rest);
            let _ = state.set_var("OPTIND", (optind + 1).to_string());
            state.getopts_char_off = 0;
            let _ = state.set_var(varname, opt_ch.to_string());
            return ExecFlow::Normal(0);
        }
        if let Some(next_a) = target_args.get(arg_idx + 1) {
            let _ = state.set_var("OPTARG", next_a.clone());
            let _ = state.set_var("OPTIND", (optind + 2).to_string());
            state.getopts_char_off = 0;
            let _ = state.set_var(varname, opt_ch.to_string());
            return ExecFlow::Normal(0);
        }
        let _ = state.set_var("OPTIND", (optind + 1).to_string());
        state.getopts_char_off = 0;
        if silent {
            let _ = state.set_var(varname, ":".to_owned());
            let _ = state.set_var("OPTARG", opt_ch.to_string());
        } else {
            let _ = writeln!(
                std::io::stderr(),
                "orsh: option requires an argument -- {opt_ch}"
            );
            let _ = state.set_var(varname, "?".to_owned());
            let _ = state.scopes.unset_var("OPTARG");
        }
        return ExecFlow::Normal(0);
    }

    advance_optind(state, optind, ch_off + 1, chars.len());
    let _ = state.scopes.unset_var("OPTARG");
    let _ = state.set_var(varname, opt_ch.to_string());
    ExecFlow::Normal(0)
}

fn advance_optind(state: &mut ShellState, optind: usize, next_off: usize, total: usize) {
    if next_off < total {
        state.getopts_char_off = next_off;
    } else {
        let _ = state.set_var("OPTIND", (optind + 1).to_string());
        state.getopts_char_off = 0;
    }
}

fn is_keyword(w: &str) -> bool {
    matches!(
        w,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "for"
            | "in"
            | "do"
            | "done"
            | "while"
            | "until"
            | "case"
            | "esac"
            | "function"
            | "time"
            | "{"
            | "}"
            | "[["
            | "]]"
            | "!"
    )
}
