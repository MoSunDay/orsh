//! Alias and `let` builtins (`alias`, `unalias`, `let`).

use std::io::Write;

use crate::arith::eval_arith;
use crate::exec::ExecFlow;
use crate::expand::split::shell_quote;
use crate::state::ShellState;

pub fn cmd_let(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        let _ = writeln!(std::io::stderr(), "orsh: let: expression expected");
        return ExecFlow::Normal(1);
    }
    let mut last = 0;
    for expr in args {
        match eval_arith(expr, state) {
            Ok(v) => last = v,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "orsh: let: {expr}: {e}");
                return ExecFlow::Normal(1);
            }
        }
    }
    ExecFlow::Normal(i32::from(last == 0))
}

pub fn cmd_alias(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut idx = 0;
    while idx < args.len() && (args[idx] == "-g" || args[idx] == "-s" || args[idx] == "--") {
        let is_dd = args[idx] == "--";
        idx += 1;
        if is_dd {
            break;
        }
    }
    let items = &args[idx..];
    let mut out = std::io::stdout().lock();
    if items.is_empty() {
        let mut keys: Vec<&String> = state.aliases.keys().collect();
        keys.sort();
        for k in keys {
            let _ = writeln!(out, "alias {k}={}", shell_quote(&state.aliases[k]));
        }
        return ExecFlow::Normal(0);
    }
    let mut status = 0;
    for item in items {
        if let Some((k, v)) = item.split_once('=') {
            state.aliases.insert(k.to_owned(), v.to_owned());
        } else if let Some(v) = state.aliases.get(item) {
            let _ = writeln!(out, "alias {item}={}", shell_quote(v));
        } else {
            let _ = writeln!(std::io::stderr(), "orsh: alias: {item}: not found");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

pub fn cmd_unalias(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut status = 0;
    for a in args {
        if a == "-a" {
            state.aliases.clear();
            return ExecFlow::Normal(0);
        }
        if state.aliases.remove(a).is_none() {
            let _ = writeln!(std::io::stderr(), "orsh: unalias: {a}: not found");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}
