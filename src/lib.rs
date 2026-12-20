//! `orsh` — Pure-Rust high-performance shell with Bash-aligned scripting
//! and native Zsh interactive experience (themes, fzf, autosuggestions, completion).

pub mod arith;
pub mod ast;
pub mod builtins;
pub mod compat;
pub mod complete;
pub mod exec;
pub mod expand;
pub mod fzf;
pub mod history;
pub mod jobs;
pub mod lexer;
pub mod line_editor;
pub mod parser;
pub mod prompt;
pub mod regex;
pub mod repl;
pub mod state;
pub mod sys;

/// CLI invocation configuration parsed from process arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliConfig {
    pub command: Option<String>,
    pub script_path: Option<String>,
    pub argv0: String,
    pub positional_args: Vec<String>,
    pub interactive: Option<bool>,
    pub login: bool,
    pub norc: bool,
    pub read_stdin: bool,
    pub show_version: bool,
    pub show_help: bool,
    pub set_opts: Vec<(String, bool)>,
}

/// Pure function parsing raw CLI arguments (including `argv[0]`) into `CliConfig`.
pub fn parse_cli_args(args: &[String]) -> Result<CliConfig, String> {
    let raw0 = args.first().map(String::as_str).unwrap_or("orsh");
    let mut login = raw0.starts_with('-');
    let mut interactive: Option<bool> = None;
    let mut norc = false;
    let mut read_stdin = false;
    let mut show_version = false;
    let mut show_help = false;
    let mut command: Option<String> = None;
    let mut script_path: Option<String> = None;
    let mut argv0 = raw0.to_owned();
    let mut positional_args = Vec::new();
    let mut set_opts: Vec<(String, bool)> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            i += 1;
            break;
        }
        if arg == "--version" || arg == "-V" {
            show_version = true;
            i += 1;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            show_help = true;
            i += 1;
            continue;
        }
        if arg == "--login" {
            login = true;
            i += 1;
            continue;
        }
        if arg == "--norc" || arg == "--noprofile" {
            norc = true;
            i += 1;
            continue;
        }
        if arg == "-o" || arg == "+o" {
            let enable = arg == "-o";
            if let Some(opt_name) = args.get(i + 1) {
                set_opts.push((opt_name.clone(), enable));
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if arg == "-c" {
            i += 1;
            let cmd = args
                .get(i)
                .ok_or_else(|| "orsh: -c: option requires an argument".to_owned())?;
            command = Some(cmd.clone());
            i += 1;
            if let Some(a0) = args.get(i) {
                argv0 = a0.clone();
                i += 1;
                positional_args.extend(args[i..].iter().cloned());
            }
            return Ok(CliConfig {
                command,
                script_path,
                argv0,
                positional_args,
                interactive,
                login,
                norc,
                read_stdin,
                show_version,
                show_help,
                set_opts,
            });
        }
        if arg.starts_with('-') && arg.len() > 1 && !arg.starts_with("--") {
            let mut chars = arg[1..].chars().peekable();
            while let Some(ch) = chars.next() {
                match ch {
                    'i' => interactive = Some(true),
                    'l' => login = true,
                    's' => read_stdin = true,
                    'e' => set_opts.push(("errexit".to_owned(), true)),
                    'u' => set_opts.push(("nounset".to_owned(), true)),
                    'x' => set_opts.push(("xtrace".to_owned(), true)),
                    'f' => set_opts.push(("noglob".to_owned(), true)),
                    'n' => set_opts.push(("noexec".to_owned(), true)),
                    'c' => {
                        let rest: String = chars.collect();
                        let cmd = if !rest.is_empty() {
                            rest
                        } else {
                            i += 1;
                            args.get(i)
                                .ok_or_else(|| "orsh: -c: option requires an argument".to_owned())?
                                .clone()
                        };
                        command = Some(cmd);
                        i += 1;
                        if let Some(a0) = args.get(i) {
                            argv0 = a0.clone();
                            i += 1;
                            positional_args.extend(args[i..].iter().cloned());
                        }
                        return Ok(CliConfig {
                            command,
                            script_path,
                            argv0,
                            positional_args,
                            interactive,
                            login,
                            norc,
                            read_stdin,
                            show_version,
                            show_help,
                            set_opts,
                        });
                    }
                    _ => {}
                }
            }
            i += 1;
            continue;
        }
        break;
    }

    if !read_stdin && i < args.len() {
        script_path = Some(args[i].clone());
        argv0 = args[i].clone();
        positional_args.extend(args[i + 1..].iter().cloned());
    } else if read_stdin && i < args.len() {
        positional_args.extend(args[i..].iter().cloned());
    }

    Ok(CliConfig {
        command,
        script_path,
        argv0,
        positional_args,
        interactive,
        login,
        norc,
        read_stdin,
        show_version,
        show_help,
        set_opts,
    })
}

pub const VERSION_STRING: &str = concat!(
    "orsh ",
    env!("CARGO_PKG_VERSION"),
    " (x86_64-unknown-linux-gnu; bash-aligned + zsh-interactive)"
);

pub const HELP_STRING: &str = "\
Usage: orsh [OPTIONS] [SCRIPT [ARGS...]]

Options:
  -c COMMAND     Execute COMMAND string
  -i             Force interactive mode
  -l, --login    Run as a login shell
  -s             Read commands from standard input
  --norc         Skip loading ~/.orshrc / ~/.zshrc
  -V, --version  Show version information
  -h, --help     Show this help message";

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn parses_command_with_positional_args() {
        let cfg = parse_cli_args(&s(&["orsh", "-c", "echo $0 $1", "my0", "arg1"])).unwrap();
        assert_eq!(cfg.command.as_deref(), Some("echo $0 $1"));
        assert_eq!(cfg.argv0, "my0");
        assert_eq!(cfg.positional_args, s(&["arg1"]));
    }

    #[test]
    fn detects_login_from_leading_dash_argv0() {
        let cfg = parse_cli_args(&s(&["-orsh"])).unwrap();
        assert!(cfg.login);
    }

    #[test]
    fn parses_script_and_combined_flags() {
        let cfg = parse_cli_args(&s(&["orsh", "-il", "script.sh", "a", "b"])).unwrap();
        assert!(cfg.login);
        assert_eq!(cfg.interactive, Some(true));
        assert_eq!(cfg.script_path.as_deref(), Some("script.sh"));
        assert_eq!(cfg.positional_args, s(&["a", "b"]));
    }
}
