//! Job-control builtins (`jobs`, `fg`, `bg`, `wait`, `kill`, `disown`) and lightweight
//! Zsh interactive compatibility builtins (`zle`, `bindkey`, `setopt`, `unsetopt`, `print`, `zstyle`, `autoload`, `compdef`, `emulate`).

use std::io::Write;

use crate::exec::ExecFlow;
use crate::jobs::{JobStatus, JobTable};
use crate::state::ShellState;
use crate::sys::proc::{get_pid, kill_pid};
use crate::sys::signal::signal_from_name;

pub fn cmd_jobs(args: &[String], jobs: &mut JobTable) -> ExecFlow {
    jobs.poll_and_reap();
    let long = args.iter().any(|a| a == "-l");
    let pids_only = args.iter().any(|a| a == "-p");
    let running_only = args.iter().any(|a| a == "-r");
    let stopped_only = args.iter().any(|a| a == "-s");

    let mut out = std::io::stdout().lock();
    for j in jobs.jobs() {
        if running_only && !matches!(j.status, JobStatus::Running) {
            continue;
        }
        if stopped_only && !matches!(j.status, JobStatus::Stopped(_)) {
            continue;
        }
        if pids_only {
            let _ = writeln!(out, "{}", j.pgid);
            continue;
        }
        let st_str = match j.status {
            JobStatus::Running => "Running",
            JobStatus::Stopped(_) => "Stopped",
            JobStatus::Done(0) => "Done",
            JobStatus::Done(_) => "Exit",
        };
        if long {
            let _ = writeln!(
                out,
                "[{}]{} {} {st_str}\t\t{}",
                j.id,
                jobs.format_marker(j.id),
                j.pgid,
                j.command
            );
        } else {
            let _ = writeln!(
                out,
                "[{}]{}  {st_str}\t\t{}",
                j.id,
                jobs.format_marker(j.id),
                j.command
            );
        }
    }
    ExecFlow::Normal(0)
}

pub fn cmd_fg(args: &[String], jobs: &mut JobTable) -> ExecFlow {
    let spec = args.first().map(String::as_str);
    let jid = match jobs.resolve_spec(spec) {
        Ok(id) => id,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: fg: {e}");
            return ExecFlow::Normal(1);
        }
    };
    match jobs.foreground_job(jid, get_pid()) {
        Ok(code) => ExecFlow::Normal(code),
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: fg: {e}");
            ExecFlow::Normal(1)
        }
    }
}

pub fn cmd_bg(args: &[String], jobs: &mut JobTable) -> ExecFlow {
    let spec = args.first().map(String::as_str);
    let jid = match jobs.resolve_spec(spec) {
        Ok(id) => id,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: bg: {e}");
            return ExecFlow::Normal(1);
        }
    };
    match jobs.background_job(jid) {
        Ok(msg) => {
            let _ = writeln!(std::io::stdout(), "{msg}");
            ExecFlow::Normal(0)
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: bg: {e}");
            ExecFlow::Normal(1)
        }
    }
}

pub fn cmd_wait(args: &[String], state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let mut wait_any = false;
    let mut pid_var: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        if a == "--" {
            idx += 1;
            break;
        }
        if a == "-n" || a == "-f" {
            if a == "-n" {
                wait_any = true;
            }
            idx += 1;
        } else if a == "-p" {
            pid_var = args.get(idx + 1).cloned();
            idx += 2;
        } else if a.starts_with("-n") && a.len() > 2 {
            wait_any = true;
            if a.contains('p') {
                pid_var = args.get(idx + 1).cloned();
                idx += 2;
            } else {
                idx += 1;
            }
        } else {
            break;
        }
    }
    let targets = &args[idx..];
    if wait_any {
        return match jobs.wait_any_single(targets) {
            Some((pid, code)) => {
                if let Some(ref v) = pid_var {
                    let _ = state.set_var(v, pid.to_string());
                }
                ExecFlow::Normal(code)
            }
            None => {
                if let Some(ref v) = pid_var {
                    let _ = state.scopes.unset_var(v);
                }
                ExecFlow::Normal(127)
            }
        };
    }
    if targets.is_empty() {
        return ExecFlow::Normal(jobs.wait_pid_or_job(None));
    }
    let mut code = 0;
    for a in targets {
        if let Some(ref v) = pid_var {
            let _ = state.set_var(v, a.clone());
        }
        code = jobs.wait_pid_or_job(Some(a));
    }
    ExecFlow::Normal(code)
}

pub fn cmd_disown(args: &[String], jobs: &mut JobTable) -> ExecFlow {
    if args.iter().any(|a| a == "-a") {
        jobs.disown_all();
        return ExecFlow::Normal(0);
    }
    let spec = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str);
    match jobs.resolve_spec(spec).and_then(|id| jobs.disown_job(id)) {
        Ok(()) => ExecFlow::Normal(0),
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            ExecFlow::Normal(1)
        }
    }
}

pub fn cmd_kill(args: &[String], jobs: &JobTable) -> ExecFlow {
    if args.is_empty() {
        let _ = writeln!(
            std::io::stderr(),
            "orsh: kill: usage: kill [-s sig | -sig] pid | %job ..."
        );
        return ExecFlow::Normal(2);
    }
    if args[0] == "-l" || args[0] == "-L" {
        let _ = writeln!(
            std::io::stdout(),
            " 1) SIGHUP  2) SIGINT  3) SIGQUIT  9) SIGKILL 15) SIGTERM 18) SIGCONT 19) SIGSTOP 20) SIGTSTP"
        );
        return ExecFlow::Normal(0);
    }
    let mut sig = libc::SIGTERM;
    let mut idx = 0;
    if args[0] == "-s" || args[0] == "-n" {
        if let Some(s) = args.get(1) {
            match signal_from_name(s) {
                Some(n) => sig = n,
                None => {
                    let _ = writeln!(std::io::stderr(), "orsh: kill: {s}: invalid signal");
                    return ExecFlow::Normal(1);
                }
            }
            idx = 2;
        }
    } else if args[0].starts_with('-') && args[0] != "--" && args[0].len() > 1 {
        if let Some(n) = signal_from_name(&args[0][1..]) {
            sig = n;
            idx = 1;
        }
    }
    if args.get(idx).map(String::as_str) == Some("--") {
        idx += 1;
    }
    let mut status = 0;
    for target in &args[idx..] {
        let pid = if target.starts_with('%') {
            match jobs.resolve_spec(Some(target)) {
                Ok(jid) => jobs
                    .jobs()
                    .iter()
                    .find(|j| j.id == jid)
                    .map(|j| -j.pgid)
                    .unwrap_or(0),
                Err(e) => {
                    let _ = writeln!(std::io::stderr(), "orsh: kill: {e}");
                    status = 1;
                    continue;
                }
            }
        } else if let Ok(p) = target.parse::<libc::pid_t>() {
            p
        } else {
            let _ = writeln!(std::io::stderr(), "orsh: kill: {target}: invalid pid");
            status = 1;
            continue;
        };
        if let Err(e) = kill_pid(pid, sig) {
            let _ = writeln!(std::io::stderr(), "orsh: kill: ({pid}) - {e}");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

/// Zsh `zle` compatibility builtin: registers `zle -N <widget> [func]` for `~/.zshrc` hooks (e.g. `xconsoler`).
pub fn cmd_zle(args: &[String], state: &mut ShellState) -> ExecFlow {
    let Some(first) = args.first().map(String::as_str) else {
        return ExecFlow::Normal(0);
    };
    match first {
        "-N" => {
            if let Some(widget) = args.get(1) {
                let func = args.get(2).unwrap_or(widget);
                state.zle_widgets.insert(widget.clone(), func.clone());
            }
        }
        "-I" | "reset-prompt" | "-R" => {}
        _ => {}
    }
    ExecFlow::Normal(0)
}

/// Zsh `bindkey` compatibility builtin: registers `bindkey [-M keymap] <seq> <widget>`.
pub fn cmd_bindkey(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        let mut out = std::io::stdout().lock();
        let mut keys: Vec<&String> = state.key_bindings.keys().collect();
        keys.sort();
        for k in keys {
            let _ = writeln!(out, "\"{k}\" {}", state.key_bindings[k]);
        }
        return ExecFlow::Normal(0);
    }
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-M" => idx += 2,
            "-e" => {
                state.options.emacs_mode = true;
                state.options.vi_mode = false;
                return ExecFlow::Normal(0);
            }
            "-v" => {
                state.options.vi_mode = true;
                state.options.emacs_mode = false;
                return ExecFlow::Normal(0);
            }
            "-l" => {
                let _ = writeln!(std::io::stdout(), "emacs\nmain\nvicmd\nviins");
                return ExecFlow::Normal(0);
            }
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
    }
    if let (Some(key), Some(widget)) = (args.get(idx), args.get(idx + 1)) {
        state
            .key_bindings
            .insert(key.to_ascii_lowercase(), widget.clone());
    }
    ExecFlow::Normal(0)
}

/// Zsh `setopt` / `unsetopt` compatibility shim mapping common Zsh options onto `ShellOptions`.
pub fn cmd_setopt(args: &[String], enable: bool, state: &mut ShellState) -> ExecFlow {
    for raw in args {
        let norm: String = raw
            .chars()
            .filter(|&c| c != '_')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let (eff_name, eff_val) = if let Some(stripped) = norm.strip_prefix("no") {
            (stripped, !enable)
        } else {
            (norm.as_str(), enable)
        };
        match eff_name {
            "autocd" => state.options.autocd = eff_val,
            "globdots" => state.options.dotglob = eff_val,
            "nullglob" => state.options.nullglob = eff_val,
            "extendedglob" => state.options.extglob = eff_val,
            "aliases" => state.options.expand_aliases = eff_val,
            "errexit" => state.options.errexit = eff_val,
            "nounset" => state.options.nounset = eff_val,
            "pipefail" => state.options.pipefail = eff_val,
            "xtrace" => state.options.xtrace = eff_val,
            "noclobber" | "clobber" => {
                state.options.noclobber = if eff_name == "clobber" {
                    !eff_val
                } else {
                    eff_val
                }
            }
            _ => {}
        }
    }
    ExecFlow::Normal(0)
}

/// Zsh `print` compatibility builtin (`-r`, `-n`, `-l`, `-u2`).
pub fn cmd_print_zsh(args: &[String]) -> ExecFlow {
    let mut no_nl = false;
    let mut per_line = false;
    let mut to_stderr = false;
    let mut idx = 0;
    while idx < args.len() && args[idx].starts_with('-') && args[idx].len() > 1 {
        if args[idx] == "--" || args[idx] == "-" {
            idx += 1;
            break;
        }
        if args[idx] == "-u2" {
            to_stderr = true;
            idx += 1;
            continue;
        }
        for c in args[idx][1..].chars() {
            match c {
                'n' => no_nl = true,
                'l' => per_line = true,
                'r' | 'P' => {}
                _ => {}
            }
        }
        idx += 1;
    }
    let sep = if per_line { "\n" } else { " " };
    let text = args[idx..].join(sep);
    if to_stderr {
        if no_nl {
            let _ = write!(std::io::stderr(), "{text}");
        } else {
            let _ = writeln!(std::io::stderr(), "{text}");
        }
    } else if no_nl {
        let _ = write!(std::io::stdout(), "{text}");
    } else {
        let _ = writeln!(std::io::stdout(), "{text}");
    }
    ExecFlow::Normal(0)
}
