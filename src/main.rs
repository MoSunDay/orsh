//! `orsh` binary entry point.

use std::io::Read;
use std::process::ExitCode;

use orsh::compat::load_startup_rc;
use orsh::exec::{eval_str, run_exit_trap};
use orsh::jobs::JobTable;
use orsh::repl::run_interactive_repl;
use orsh::state::ShellState;
use orsh::sys::tty::is_tty;
use orsh::{parse_cli_args, HELP_STRING, VERSION_STRING};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let cfg = match parse_cli_args(&args) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };

    if cfg.show_version {
        println!("{VERSION_STRING}");
        return ExitCode::SUCCESS;
    }
    if cfg.show_help {
        println!("{HELP_STRING}");
        return ExitCode::SUCCESS;
    }

    let interactive = cfg.interactive.unwrap_or_else(|| {
        cfg.command.is_none() && cfg.script_path.is_none() && is_tty(0) && is_tty(2)
    });

    let mut state = ShellState::from_env(cfg.argv0, cfg.positional_args, interactive, cfg.login);
    for (opt_name, enabled) in &cfg.set_opts {
        let _ = state.options.set_named_option(opt_name, *enabled);
    }
    let mut jobs = JobTable::new();

    if interactive || cfg.login {
        load_startup_rc(&mut state, &mut jobs, cfg.norc, cfg.login);
    }

    let code = if let Some(cmd) = cfg.command {
        eval_str(&cmd, &mut state, &mut jobs)
    } else if let Some(path) = cfg.script_path {
        match std::fs::read_to_string(&path) {
            Ok(content) => eval_str(&content, &mut state, &mut jobs),
            Err(e) => {
                eprintln!("orsh: {path}: {e}");
                127
            }
        }
    } else if interactive && is_tty(0) {
        run_interactive_repl(&mut state, &mut jobs)
    } else {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        eval_str(&buf, &mut state, &mut jobs)
    };

    run_exit_trap(&mut state, &mut jobs);
    ExitCode::from((code & 0xFF) as u8)
}
