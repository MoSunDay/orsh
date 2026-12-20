//! Bash 5.2 programmable completion builtins (`complete` and `compgen`).

use std::collections::BTreeSet;
use std::io::Write;

use crate::complete::compgen::generate_from_spec;
use crate::complete::path_cache::PathExecCache;
use crate::exec::ExecFlow;
use crate::expand::split::shell_quote;
use crate::jobs::JobTable;
use crate::state::ShellState;

/// Programmable completion specification stored per command (or `-D` default).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompSpec {
    pub options: BTreeSet<String>,
    pub short_flags: Vec<char>,
    pub actions: Vec<String>,
    pub glob: Option<String>,
    pub wordlist: Option<String>,
    pub function: Option<String>,
    pub command: Option<String>,
    pub filter_pat: Option<String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
}

impl CompSpec {
    pub fn is_empty(&self) -> bool {
        self.options.is_empty()
            && self.short_flags.is_empty()
            && self.actions.is_empty()
            && self.glob.is_none()
            && self.wordlist.is_none()
            && self.function.is_none()
            && self.command.is_none()
            && self.filter_pat.is_none()
            && self.prefix.is_none()
            && self.suffix.is_none()
    }

    pub fn has_option(&self, opt: &str) -> bool {
        self.options.contains(opt)
    }

    /// Formats a `complete` spec matching GNU Bash `complete -p` output.
    pub fn format_rule(&self, target: &str) -> String {
        let mut parts = vec!["complete".to_owned()];
        for opt in &self.options {
            parts.push("-o".to_owned());
            parts.push(opt.clone());
        }
        for act in &self.actions {
            parts.push("-A".to_owned());
            parts.push(act.clone());
        }
        for &f in &self.short_flags {
            parts.push(format!("-{f}"));
        }
        if let Some(g) = &self.glob {
            parts.push("-G".to_owned());
            parts.push(shell_quote(g));
        }
        if let Some(w) = &self.wordlist {
            parts.push("-W".to_owned());
            parts.push(shell_quote(w));
        }
        if let Some(f) = &self.function {
            parts.push("-F".to_owned());
            parts.push(f.clone());
        }
        if let Some(c) = &self.command {
            parts.push("-C".to_owned());
            parts.push(shell_quote(c));
        }
        if let Some(x) = &self.filter_pat {
            parts.push("-X".to_owned());
            parts.push(shell_quote(x));
        }
        if let Some(p) = &self.prefix {
            parts.push("-P".to_owned());
            parts.push(shell_quote(p));
        }
        if let Some(s) = &self.suffix {
            parts.push("-S".to_owned());
            parts.push(shell_quote(s));
        }
        parts.push(target.to_owned());
        parts.join(" ")
    }
}

struct ParsedArgs {
    spec: CompSpec,
    print_mode: bool,
    remove_mode: bool,
    default_mode: bool,
    rest: Vec<String>,
}

fn parse_comp_args(args: &[String], is_complete: bool) -> Result<ParsedArgs, String> {
    let mut out = ParsedArgs {
        spec: CompSpec::default(),
        print_mode: false,
        remove_mode: false,
        default_mode: false,
        rest: Vec::new(),
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            out.rest.extend_from_slice(&args[i + 1..]);
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            out.rest.extend_from_slice(&args[i..]);
            break;
        }
        let chars: Vec<char> = arg[1..].chars().collect();
        let mut ci = 0;
        while ci < chars.len() {
            let c = chars[ci];
            let take_val = |i: &mut usize, ci: usize| -> Result<String, String> {
                if ci + 1 < chars.len() {
                    return Ok(chars[ci + 1..].iter().collect());
                }
                *i += 1;
                args.get(*i)
                    .cloned()
                    .ok_or_else(|| format!("-{c}: option requires an argument"))
            };
            match c {
                'p' if is_complete => out.print_mode = true,
                'r' if is_complete => out.remove_mode = true,
                'D' if is_complete => out.default_mode = true,
                'E' | 'I' if is_complete => {}
                'a' | 'b' | 'c' | 'd' | 'e' | 'f' | 'g' | 'j' | 'k' | 's' | 'u' | 'v' => {
                    if !out.spec.short_flags.contains(&c) {
                        out.spec.short_flags.push(c);
                    }
                }
                'A' => {
                    out.spec.actions.push(take_val(&mut i, ci)?);
                    break;
                }
                'o' => {
                    out.spec.options.insert(take_val(&mut i, ci)?);
                    break;
                }
                'G' => {
                    out.spec.glob = Some(take_val(&mut i, ci)?);
                    break;
                }
                'W' => {
                    out.spec.wordlist = Some(take_val(&mut i, ci)?);
                    break;
                }
                'F' => {
                    out.spec.function = Some(take_val(&mut i, ci)?);
                    break;
                }
                'C' => {
                    out.spec.command = Some(take_val(&mut i, ci)?);
                    break;
                }
                'X' => {
                    out.spec.filter_pat = Some(take_val(&mut i, ci)?);
                    break;
                }
                'P' => {
                    out.spec.prefix = Some(take_val(&mut i, ci)?);
                    break;
                }
                'S' => {
                    out.spec.suffix = Some(take_val(&mut i, ci)?);
                    break;
                }
                other => return Err(format!("-{other}: invalid option")),
            }
            ci += 1;
        }
        i += 1;
    }
    Ok(out)
}

/// Builtin `complete`: registers, prints (`-p`), or removes (`-r`) command completion specs.
pub fn cmd_complete(args: &[String], state: &mut ShellState) -> ExecFlow {
    let parsed = match parse_comp_args(args, true) {
        Ok(p) => p,
        Err(msg) => {
            let _ = writeln!(std::io::stderr(), "orsh: complete: {msg}");
            return ExecFlow::Normal(2);
        }
    };

    if parsed.remove_mode {
        if parsed.default_mode {
            state.default_completion = None;
            return ExecFlow::Normal(0);
        }
        if parsed.rest.is_empty() {
            state.completions.clear();
            state.default_completion = None;
            return ExecFlow::Normal(0);
        }
        let mut status = 0;
        for name in &parsed.rest {
            if state.completions.remove(name).is_none() {
                let _ = writeln!(
                    std::io::stderr(),
                    "complete: {name}: no completion specification"
                );
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }

    let want_print = parsed.print_mode
        || (parsed.rest.is_empty() && !parsed.default_mode && parsed.spec.is_empty());
    if want_print {
        let mut out = std::io::stdout().lock();
        if parsed.default_mode {
            if let Some(spec) = &state.default_completion {
                let _ = writeln!(out, "{}", spec.format_rule("-D"));
                return ExecFlow::Normal(0);
            }
            let _ = writeln!(
                std::io::stderr(),
                "complete: -D: no completion specification"
            );
            return ExecFlow::Normal(1);
        }
        if parsed.rest.is_empty() {
            if let Some(spec) = &state.default_completion {
                let _ = writeln!(out, "{}", spec.format_rule("-D"));
            }
            for (name, spec) in &state.completions {
                let _ = writeln!(out, "{}", spec.format_rule(name));
            }
            return ExecFlow::Normal(0);
        }
        let mut status = 0;
        for name in &parsed.rest {
            if let Some(spec) = state.completions.get(name) {
                let _ = writeln!(out, "{}", spec.format_rule(name));
            } else {
                let _ = writeln!(
                    std::io::stderr(),
                    "complete: {name}: no completion specification"
                );
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }

    if parsed.default_mode {
        state.default_completion = Some(parsed.spec.clone());
    }
    for name in parsed.rest {
        state.completions.insert(name, parsed.spec.clone());
    }
    ExecFlow::Normal(0)
}

/// Builtin `compgen`: generates matching completion words and prints one per line.
pub fn cmd_compgen(args: &[String], state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let parsed = match parse_comp_args(args, false) {
        Ok(p) => p,
        Err(msg) => {
            let _ = writeln!(std::io::stderr(), "orsh: compgen: {msg}");
            return ExecFlow::Normal(2);
        }
    };
    let word = parsed.rest.first().map(String::as_str).unwrap_or("");
    let mut path_cache = PathExecCache::new();
    let matches = generate_from_spec(&parsed.spec, word, state, Some(jobs), &mut path_cache);
    let mut out = std::io::stdout().lock();
    for m in &matches {
        let _ = writeln!(out, "{m}");
    }
    ExecFlow::Normal(if matches.is_empty() { 1 } else { 0 })
}
