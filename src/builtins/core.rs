//! Core navigation, control-flow, and evaluation builtins (`cd`, `pwd`, `pushd`, `popd`, `dirs`,
//! `source`, `eval`, `exec`, `shift`, `exit`, `return`, `break`, `continue`, `true`, `false`, `:`).

use std::ffi::CString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::exec::pipeline::resolve_command_path;
use crate::exec::{eval_str_flow, ExecFlow};
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::proc::execve_raw;

pub fn cmd_cd(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut physical = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-P" => physical = true,
            "-L" => physical = false,
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
        idx += 1;
    }

    let raw_arg = args.get(idx).map(String::as_str);
    let mut print_dir = false;
    let target: String = match raw_arg {
        None => match state.get_var_str("HOME") {
            Some(h) if !h.is_empty() => h,
            _ => {
                let _ = writeln!(std::io::stderr(), "orsh: cd: HOME not set");
                return ExecFlow::Normal(1);
            }
        },
        Some("-") => {
            print_dir = true;
            match state.get_var_str("OLDPWD") {
                Some(old) if !old.is_empty() => old,
                _ => {
                    let _ = writeln!(std::io::stderr(), "orsh: cd: OLDPWD not set");
                    return ExecFlow::Normal(1);
                }
            }
        }
        Some(s)
            if s.starts_with('-') && s.len() >= 2 && s[1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            // Zsh `cd -1`..`cd -9` dirstack shortcut
            let n: usize = s[1..].parse().unwrap_or(0);
            if let Some(d) = state.dir_stack.get(n).cloned() {
                print_dir = true;
                d
            } else {
                let _ = writeln!(
                    std::io::stderr(),
                    "orsh: cd: no such directory stack entry: {s}"
                );
                return ExecFlow::Normal(1);
            }
        }
        Some(s) => resolve_cd_target(s, state, &mut print_dir),
    };

    let cur_pwd = state
        .get_var_str("PWD")
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "/".to_owned());

    let logical_path = if target.starts_with('/') {
        normalize_logical_path(&target)
    } else {
        normalize_logical_path(&format!("{cur_pwd}/{target}"))
    };

    let chdir_arg = if physical {
        target.as_str()
    } else {
        logical_path.as_str()
    };
    let res = std::env::set_current_dir(chdir_arg).or_else(|_| std::env::set_current_dir(&target));
    if let Err(e) = res {
        let _ = writeln!(std::io::stderr(), "orsh: cd: {target}: {e}");
        return ExecFlow::Normal(1);
    }

    let new_pwd = if physical {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(logical_path)
    } else {
        logical_path
    };

    if print_dir {
        let _ = writeln!(std::io::stdout(), "{new_pwd}");
    }
    state.update_pwd(new_pwd);
    ExecFlow::Normal(0)
}

fn resolve_cd_target(arg: &str, state: &ShellState, print_dir: &mut bool) -> String {
    if arg.starts_with('/') || arg.starts_with('.') {
        return arg.to_owned();
    }
    if let Some(cdpath) = state.get_var_str("CDPATH") {
        for base in cdpath.split(':') {
            let candidate = if base.is_empty() {
                PathBuf::from(arg)
            } else {
                Path::new(base).join(arg)
            };
            if candidate.is_dir() {
                if !base.is_empty() {
                    *print_dir = true;
                }
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    arg.to_owned()
}

fn normalize_logical_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for comp in Path::new(path).components() {
        match comp {
            Component::RootDir => {}
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(os) => {
                if let Some(s) = os.to_str() {
                    parts.push(s);
                }
            }
            Component::Prefix(_) => {}
        }
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

pub fn cmd_pwd(args: &[String], state: &ShellState) -> ExecFlow {
    let mut physical = false;
    for a in args {
        match a.as_str() {
            "-P" => physical = true,
            "-L" => physical = false,
            _ => {}
        }
    }
    let out = if physical {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        state
            .get_var_str("PWD")
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default()
    };
    let _ = writeln!(std::io::stdout(), "{out}");
    ExecFlow::Normal(0)
}

pub fn cmd_pushd(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        if state.dir_stack.len() < 2 {
            let _ = writeln!(std::io::stderr(), "orsh: pushd: no other directory");
            return ExecFlow::Normal(1);
        }
        state.dir_stack.swap(0, 1);
        let top = state.dir_stack[0].clone();
        if std::env::set_current_dir(&top).is_err() {
            return ExecFlow::Normal(1);
        }
        let _ = state.set_var("PWD", top);
        print_dirstack(state, false);
        return ExecFlow::Normal(0);
    }
    let cur = state.get_var_str("PWD").unwrap_or_else(|| ".".to_owned());
    let flow = cmd_cd(args, state);
    if flow.code() == 0 {
        state.dir_stack.insert(1, cur);
        print_dirstack(state, false);
    }
    flow
}

pub fn cmd_popd(state: &mut ShellState) -> ExecFlow {
    if state.dir_stack.len() <= 1 {
        let _ = writeln!(std::io::stderr(), "orsh: popd: directory stack empty");
        return ExecFlow::Normal(1);
    }
    state.dir_stack.remove(0);
    let top = state.dir_stack[0].clone();
    if let Err(e) = std::env::set_current_dir(&top) {
        let _ = writeln!(std::io::stderr(), "orsh: popd: {top}: {e}");
        return ExecFlow::Normal(1);
    }
    let _ = state.set_var("PWD", top);
    print_dirstack(state, false);
    ExecFlow::Normal(0)
}

pub fn cmd_dirs(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut numbered = false;
    for a in args {
        match a.as_str() {
            "-c" => {
                if let Some(first) = state.dir_stack.first().cloned() {
                    state.dir_stack = vec![first];
                }
                return ExecFlow::Normal(0);
            }
            "-v" => numbered = true,
            _ => {}
        }
    }
    print_dirstack(state, numbered);
    ExecFlow::Normal(0)
}

fn print_dirstack(state: &ShellState, numbered: bool) {
    let home = state.get_var_str("HOME").unwrap_or_default();
    let mut out = std::io::stdout().lock();
    if numbered {
        for (idx, d) in state.dir_stack.iter().enumerate() {
            let disp = abbr_home(d, &home);
            let _ = writeln!(out, "{idx}\t{disp}");
        }
    } else {
        let joined: Vec<String> = state
            .dir_stack
            .iter()
            .map(|d| abbr_home(d, &home))
            .collect();
        let _ = writeln!(out, "{}", joined.join(" "));
    }
}

fn abbr_home(path: &str, home: &str) -> String {
    if !home.is_empty() && path.starts_with(home) {
        let rest = &path[home.len()..];
        if rest.is_empty() || rest.starts_with('/') {
            return format!("~{rest}");
        }
    }
    path.to_owned()
}

pub fn cmd_source(args: &[String], state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let Some(file) = args.first() else {
        let _ = writeln!(
            std::io::stderr(),
            "orsh: source: filename argument required"
        );
        return ExecFlow::Normal(2);
    };
    let resolved = resolve_source_path(file, state);
    if crate::compat::is_omz_script_path(&resolved) {
        crate::compat::activate_omz(state, jobs);
        return ExecFlow::Normal(0);
    }
    let content = match std::fs::read_to_string(&resolved) {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: source: {file}: {e}");
            return ExecFlow::Normal(1);
        }
    };
    let pushed_args = args.len() > 1;
    if pushed_args {
        state.positional_stack.push(args[1..].to_vec());
    }
    let flow = eval_str_flow(&content, state, jobs);
    if pushed_args {
        state.positional_stack.pop();
    }
    match flow {
        ExecFlow::Return(c) => ExecFlow::Normal(c),
        other => other,
    }
}

fn resolve_source_path(file: &str, state: &ShellState) -> String {
    if file.contains('/') || Path::new(file).exists() {
        return file.to_owned();
    }
    if let Some(path_env) = state.get_var_str("PATH") {
        for dir in path_env.split(':') {
            let cand = Path::new(dir).join(file);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    file.to_owned()
}

pub fn cmd_exec(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut idx = 0;
    let mut argv0_override: Option<String> = None;
    let mut clear_env = false;
    while idx < args.len() {
        match args[idx].as_str() {
            "-c" => clear_env = true,
            "-a" => {
                argv0_override = args.get(idx + 1).cloned();
                idx += 1;
            }
            "--" => {
                idx += 1;
                break;
            }
            s if s.starts_with('-') => {}
            _ => break,
        }
        idx += 1;
    }
    if idx >= args.len() {
        return ExecFlow::Normal(0);
    }
    let cmd = &args[idx];
    let path = match resolve_command_path(cmd, state) {
        Ok(p) => p,
        Err((code, msg)) => {
            let _ = writeln!(std::io::stderr(), "{msg}");
            return ExecFlow::Exit(code);
        }
    };
    let c_path = CString::new(path.as_str()).unwrap();
    let mut argv = Vec::new();
    let first = argv0_override.unwrap_or_else(|| cmd.clone());
    argv.push(CString::new(first).unwrap());
    for a in &args[idx + 1..] {
        if let Ok(cs) = CString::new(a.as_str()) {
            argv.push(cs);
        }
    }
    let envp = if clear_env {
        Vec::new()
    } else {
        state.export_env_cstrings(&[])
    };
    let err = execve_raw(&c_path, &argv, &envp);
    let _ = writeln!(std::io::stderr(), "orsh: exec: {cmd}: {err}");
    ExecFlow::Exit(126)
}
