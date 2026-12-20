//! Shell option and signal-trap builtins (`set`, `shopt`, `trap`).

use std::io::Write;

use crate::exec::ExecFlow;
use crate::expand::split::{set_quote, shell_quote};
use crate::state::ShellState;
use crate::sys::signal::{
    ignore_signal, install_trap_handler, reset_signal_default, signal_from_name, signal_name,
};

pub fn cmd_set(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        let mut out = std::io::stdout().lock();
        for (k, e) in state.scopes.merged_entries() {
            if let Some(v) = e.as_scalar_cow() {
                let _ = writeln!(out, "{k}={}", set_quote(&v));
            }
        }
        return ExecFlow::Normal(0);
    }

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            *state.positional_mut() = args[i + 1..].to_vec();
            return ExecFlow::Normal(0);
        }
        if a == "-" {
            state.options.xtrace = false;
            state.options.verbose = false;
            if i + 1 < args.len() {
                *state.positional_mut() = args[i + 1..].to_vec();
            }
            return ExecFlow::Normal(0);
        }
        if a == "-o" || a == "+o" {
            let en = a == "-o";
            if let Some(opt) = args.get(i + 1) {
                if let Err(e) = state.options.set_named_option(opt, en) {
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    return ExecFlow::Normal(1);
                }
                i += 2;
                continue;
            }
            let mut out = std::io::stdout().lock();
            for (name, val) in state.options.list_named_options() {
                if en {
                    let _ = writeln!(out, "{name:<16}\t{}", if val { "on" } else { "off" });
                } else {
                    let _ = writeln!(out, "set {}o {name}", if val { "-" } else { "+" });
                }
            }
            return ExecFlow::Normal(0);
        }
        if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
            let en = a.starts_with('-');
            let mut consumed_next = false;
            for ch in a[1..].chars() {
                if ch == 'o' {
                    if let Some(opt) = args.get(i + 1) {
                        if let Err(e) = state.options.set_named_option(opt, en) {
                            let _ = writeln!(std::io::stderr(), "orsh: {e}");
                            return ExecFlow::Normal(1);
                        }
                        consumed_next = true;
                    }
                } else if let Err(e) = state.options.set_short_flag(ch, en) {
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    return ExecFlow::Normal(1);
                }
            }
            i += if consumed_next { 2 } else { 1 };
            continue;
        }
        *state.positional_mut() = args[i..].to_vec();
        return ExecFlow::Normal(0);
    }
    ExecFlow::Normal(0)
}

pub fn cmd_shopt(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut set_mode = false;
    let mut unset_mode = false;
    let mut quiet = false;
    let mut print_cmd = false;
    let mut use_set_o = false;
    let mut idx = 0;

    while idx < args.len() && args[idx].starts_with('-') && args[idx].len() > 1 {
        if args[idx] == "--" {
            idx += 1;
            break;
        }
        for c in args[idx][1..].chars() {
            match c {
                's' => set_mode = true,
                'u' => unset_mode = true,
                'q' => quiet = true,
                'p' => print_cmd = true,
                'o' => use_set_o = true,
                _ => {
                    let _ = writeln!(std::io::stderr(), "orsh: shopt: -{c}: invalid option");
                    return ExecFlow::Normal(2);
                }
            }
        }
        idx += 1;
    }

    let names = &args[idx..];
    if (set_mode || unset_mode) && !names.is_empty() {
        let val = set_mode;
        let mut status = 0;
        for name in names {
            let res = if use_set_o {
                state.options.set_named_option(name, val)
            } else {
                state.options.set_shopt(name, val)
            };
            if let Err(e) = res {
                let _ = writeln!(std::io::stderr(), "orsh: {e}");
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }

    let all = if use_set_o {
        state.options.list_named_options()
    } else {
        state.options.list_shopts()
    };
    let mut status = 0;
    let mut out = std::io::stdout().lock();
    if names.is_empty() {
        if !quiet {
            for (k, v) in all {
                if set_mode && !v {
                    continue;
                }
                if unset_mode && v {
                    continue;
                }
                if print_cmd {
                    let _ = writeln!(out, "shopt {} {k}", if v { "-s" } else { "-u" });
                } else {
                    let _ = writeln!(out, "{k:<16}\t{}", if v { "on" } else { "off" });
                }
            }
        }
        return ExecFlow::Normal(0);
    }
    for name in names {
        match all.iter().find(|(k, _)| *k == name.as_str()) {
            Some((k, v)) => {
                if !*v {
                    status = 1;
                }
                if !quiet {
                    if print_cmd {
                        let _ = writeln!(out, "shopt {} {k}", if *v { "-s" } else { "-u" });
                    } else {
                        let _ = writeln!(out, "{k:<16}\t{}", if *v { "on" } else { "off" });
                    }
                }
            }
            None => {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: shopt: {name}: invalid shell option name"
                );
                status = 1;
            }
        }
    }
    ExecFlow::Normal(status)
}

pub fn cmd_trap(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() || (args.len() == 1 && args[0] == "-p") {
        let mut out = std::io::stdout().lock();
        let mut keys: Vec<&String> = state.traps.keys().collect();
        keys.sort();
        for k in keys {
            let _ = writeln!(out, "trap -- {} {k}", shell_quote(&state.traps[k]));
        }
        return ExecFlow::Normal(0);
    }
    if args[0] == "-l" {
        let _ = writeln!(
            std::io::stdout(),
            " 1) SIGHUP  2) SIGINT  3) SIGQUIT  9) SIGKILL 15) SIGTERM 17) SIGCHLD 18) SIGCONT 19) SIGSTOP 20) SIGTSTP"
        );
        return ExecFlow::Normal(0);
    }
    let (action, sigs): (&str, &[String]) = if args[0] == "--" {
        if args.len() < 3 {
            return ExecFlow::Normal(0);
        }
        (args[1].as_str(), &args[2..])
    } else if args.len() == 1 {
        ("-", &args[0..])
    } else {
        (args[0].as_str(), &args[1..])
    };

    for raw_sig in sigs {
        let upper = raw_sig.to_ascii_uppercase();
        let norm = match upper.as_str() {
            "0" | "EXIT" => "EXIT".to_owned(),
            "ERR" | "DEBUG" | "RETURN" => upper,
            _ => {
                let stripped = upper.strip_prefix("SIG").unwrap_or(&upper);
                if let Some(num) = signal_from_name(stripped) {
                    if action == "-" {
                        reset_signal_default(num);
                    } else if action.is_empty() {
                        ignore_signal(num);
                    } else {
                        install_trap_handler(num);
                    }
                    signal_name(num).unwrap_or(stripped).to_owned()
                } else {
                    let _ = writeln!(
                        std::io::stderr(),
                        "orsh: trap: {raw_sig}: invalid signal specification"
                    );
                    return ExecFlow::Normal(1);
                }
            }
        };
        if action == "-" {
            state.traps.remove(&norm);
        } else {
            state.traps.insert(norm, action.to_owned());
        }
    }
    ExecFlow::Normal(0)
}
