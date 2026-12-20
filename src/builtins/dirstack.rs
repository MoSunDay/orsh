//! Bash-aligned directory stack builtins (`dirs`, `pushd`, `popd`) supporting
//! `+N`, `-N`, `-n`, `-c`, `-l`, `-p`, `-v` and `DIRSTACK` synchronization.

use std::io::Write;

use crate::builtins::core::cmd_cd;
use crate::exec::ExecFlow;
use crate::state::ShellState;

pub fn cmd_pushd(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut no_cd = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-n" => {
                no_cd = true;
                idx += 1;
            }
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
    }

    let arg = args.get(idx).map(String::as_str);
    match arg {
        None => {
            if state.dir_stack.len() < 2 {
                let _ = writeln!(std::io::stderr(), "orsh: pushd: no other directory");
                return ExecFlow::Normal(1);
            }
            state.dir_stack.swap(0, 1);
            if !no_cd && cd_stack_top(state, "pushd").is_err() {
                return ExecFlow::Normal(1);
            }
            print_dirstack(state, false, false, false);
            ExecFlow::Normal(0)
        }
        Some(s) if parse_stack_offset(s).is_some() => {
            let Some(pos) = resolve_stack_index(s, state.dir_stack.len()) else {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: pushd: {s}: directory stack index out of range"
                );
                return ExecFlow::Normal(1);
            };
            state.dir_stack.rotate_left(pos);
            if !no_cd && cd_stack_top(state, "pushd").is_err() {
                return ExecFlow::Normal(1);
            }
            print_dirstack(state, false, false, false);
            ExecFlow::Normal(0)
        }
        Some(dir) => {
            if no_cd {
                let abs = if dir.starts_with('/') {
                    dir.to_owned()
                } else {
                    let cur = state.get_var_str("PWD").unwrap_or_else(|| ".".to_owned());
                    format!("{cur}/{dir}")
                };
                if state.dir_stack.is_empty() {
                    state.dir_stack.push(abs);
                } else {
                    state.dir_stack.insert(1, abs);
                }
                print_dirstack(state, false, false, false);
                return ExecFlow::Normal(0);
            }
            let cur = state.get_var_str("PWD").unwrap_or_else(|| ".".to_owned());
            let flow = cmd_cd(&[dir.to_owned()], state);
            if flow.code() == 0 {
                state.dir_stack.insert(1, cur);
                print_dirstack(state, false, false, false);
            }
            flow
        }
    }
}

pub fn cmd_popd(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut no_cd = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-n" => {
                no_cd = true;
                idx += 1;
            }
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
    }
    if state.dir_stack.len() <= 1 {
        let _ = writeln!(std::io::stderr(), "orsh: popd: directory stack empty");
        return ExecFlow::Normal(1);
    }

    let remove_idx = if let Some(s) = args.get(idx).map(String::as_str) {
        let Some(pos) = resolve_stack_index(s, state.dir_stack.len()) else {
            let _ = writeln!(
                std::io::stderr(),
                "orsh: popd: {s}: directory stack index out of range"
            );
            return ExecFlow::Normal(1);
        };
        pos
    } else if no_cd {
        1
    } else {
        0
    };

    state.dir_stack.remove(remove_idx);
    if remove_idx == 0 && !no_cd && cd_stack_top(state, "popd").is_err() {
        return ExecFlow::Normal(1);
    }
    print_dirstack(state, false, false, false);
    ExecFlow::Normal(0)
}

pub fn cmd_dirs(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut clear = false;
    let mut long = false;
    let mut per_line = false;
    let mut numbered = false;
    let mut offset_arg: Option<&str> = None;

    for a in args {
        if parse_stack_offset(a).is_some() {
            offset_arg = Some(a.as_str());
            continue;
        }
        if a == "--" {
            continue;
        }
        if a.starts_with('-') && a.len() > 1 {
            for ch in a[1..].chars() {
                match ch {
                    'c' => clear = true,
                    'l' => long = true,
                    'p' => per_line = true,
                    'v' => {
                        numbered = true;
                        per_line = true;
                    }
                    _ => {
                        let _ = writeln!(std::io::stderr(), "orsh: dirs: -{ch}: invalid option");
                        return ExecFlow::Normal(2);
                    }
                }
            }
        }
    }

    if clear {
        if let Some(first) = state.dir_stack.first().cloned() {
            state.dir_stack = vec![first];
        }
        return ExecFlow::Normal(0);
    }

    let home = state.get_var_str("HOME").unwrap_or_default();
    if let Some(off) = offset_arg {
        let Some(pos) = resolve_stack_index(off, state.dir_stack.len()) else {
            let _ = writeln!(
                std::io::stderr(),
                "orsh: dirs: {off}: directory stack index out of range"
            );
            return ExecFlow::Normal(1);
        };
        let disp = format_entry(&state.dir_stack[pos], &home, long);
        if numbered {
            let _ = writeln!(std::io::stdout(), "{pos:2}  {disp}");
        } else {
            let _ = writeln!(std::io::stdout(), "{disp}");
        }
        return ExecFlow::Normal(0);
    }

    print_dirstack(state, long, per_line, numbered);
    ExecFlow::Normal(0)
}

fn cd_stack_top(state: &mut ShellState, who: &str) -> Result<(), ()> {
    let top = state.dir_stack[0].clone();
    if let Err(e) = std::env::set_current_dir(&top) {
        let _ = writeln!(std::io::stderr(), "orsh: {who}: {top}: {e}");
        return Err(());
    }
    if let Some(old) = state.get_var_str("PWD") {
        let _ = state.scopes.set_scalar("OLDPWD", old, true);
    }
    let _ = state.scopes.set_scalar("PWD", top, true);
    Ok(())
}

fn parse_stack_offset(s: &str) -> Option<(bool, usize)> {
    let (from_left, digits) = if let Some(rest) = s.strip_prefix('+') {
        (true, rest)
    } else {
        (false, s.strip_prefix('-')?)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((from_left, digits.parse().ok()?))
}

fn resolve_stack_index(s: &str, len: usize) -> Option<usize> {
    let (from_left, n) = parse_stack_offset(s)?;
    if n >= len {
        return None;
    }
    Some(if from_left { n } else { len - 1 - n })
}

fn print_dirstack(state: &ShellState, long: bool, per_line: bool, numbered: bool) {
    let home = state.get_var_str("HOME").unwrap_or_default();
    let mut out = std::io::stdout().lock();
    if numbered {
        for (idx, d) in state.dir_stack.iter().enumerate() {
            let _ = writeln!(out, "{idx:2}  {}", format_entry(d, &home, long));
        }
    } else if per_line {
        for d in &state.dir_stack {
            let _ = writeln!(out, "{}", format_entry(d, &home, long));
        }
    } else {
        let joined: Vec<String> = state
            .dir_stack
            .iter()
            .map(|d| format_entry(d, &home, long))
            .collect();
        let _ = writeln!(out, "{}", joined.join(" "));
    }
}

fn format_entry(path: &str, home: &str, long: bool) -> String {
    if !long && !home.is_empty() && path.starts_with(home) {
        let rest = &path[home.len()..];
        if rest.is_empty() || rest.starts_with('/') {
            return format!("~{rest}");
        }
    }
    path.to_owned()
}
