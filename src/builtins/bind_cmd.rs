//! Bash `bind` builtin supporting `-l` (list readline functions), `-p`/`-P` (display bindings),
//! `-q func` (query keys for a function), `-r keyseq` (unbind), and custom `-x`/keyseq bindings.

use std::io::Write;

use crate::exec::ExecFlow;
use crate::state::ShellState;

const BUILTIN_BINDINGS: &[(&str, &str)] = &[
    ("\\C-a", "beginning-of-line"),
    ("\\C-b", "backward-char"),
    ("\\C-d", "delete-char"),
    ("\\C-e", "end-of-line"),
    ("\\C-f", "forward-char"),
    ("\\C-k", "kill-line"),
    ("\\C-l", "clear-screen"),
    ("\\C-n", "next-history"),
    ("\\C-p", "previous-history"),
    ("\\C-r", "reverse-search-history"),
    ("\\C-t", "fzf-file-widget"),
    ("\\C-u", "unix-line-discard"),
    ("\\C-w", "unix-word-rubout"),
    ("\\C-y", "yank"),
    ("\\C-_", "undo"),
    ("\\C-i", "complete"),
    ("\\C-m", "accept-line"),
    ("\\eb", "backward-word"),
    ("\\ec", "fzf-cd-widget"),
    ("\\ed", "kill-word"),
    ("\\ef", "forward-word"),
];

const READLINE_FUNCTIONS: &[&str] = &[
    "accept-line",
    "backward-char",
    "backward-delete-char",
    "backward-kill-word",
    "backward-word",
    "beginning-of-line",
    "clear-screen",
    "complete",
    "delete-char",
    "end-of-line",
    "forward-char",
    "forward-word",
    "fzf-cd-widget",
    "fzf-file-widget",
    "kill-line",
    "kill-word",
    "menu-complete",
    "next-history",
    "previous-history",
    "reverse-search-history",
    "undo",
    "unix-line-discard",
    "unix-word-rubout",
    "yank",
];

pub fn cmd_bind(args: &[String], state: &mut ShellState) -> ExecFlow {
    if args.is_empty() {
        return ExecFlow::Normal(0);
    }
    let mut out = std::io::stdout().lock();
    let mut i = 0;
    let mut status = 0;

    while i < args.len() {
        match args[i].as_str() {
            "-l" => {
                for f in READLINE_FUNCTIONS {
                    let _ = writeln!(out, "{f}");
                }
            }
            "-p" => {
                for (k, f) in BUILTIN_BINDINGS {
                    let _ = writeln!(out, "\"{k}\": {f}");
                }
                for (k, w) in &state.key_bindings {
                    let _ = writeln!(out, "\"{k}\": {w}");
                }
            }
            "-P" => {
                for (k, f) in BUILTIN_BINDINGS {
                    let _ = writeln!(out, "{f} can be found on \"{k}\".");
                }
                for (k, w) in &state.key_bindings {
                    let _ = writeln!(out, "{w} can be found on \"{k}\".");
                }
            }
            "-q" => {
                i += 1;
                let Some(func) = args.get(i) else {
                    let _ = writeln!(
                        std::io::stderr(),
                        "orsh: bind: -q: option requires an argument"
                    );
                    return ExecFlow::Normal(2);
                };
                let mut keys: Vec<String> = BUILTIN_BINDINGS
                    .iter()
                    .filter(|(_, f)| *f == func.as_str())
                    .map(|(k, _)| format!("\"{k}\""))
                    .collect();
                for (k, w) in &state.key_bindings {
                    if w == func {
                        keys.push(format!("\"{k}\""));
                    }
                }
                if keys.is_empty() {
                    let _ = writeln!(out, "{func} is not bound to any keys");
                    status = 1;
                } else {
                    let _ = writeln!(out, "{func} can be invoked via {}.", keys.join(", "));
                }
            }
            "-r" => {
                i += 1;
                if let Some(seq) = args.get(i) {
                    let norm = normalize_keyseq(seq);
                    state.key_bindings.remove(&norm);
                    state.key_bindings.remove(seq);
                }
            }
            "-x" => {
                i += 1;
                if let Some(spec) = args.get(i) {
                    register_binding_spec(spec, state);
                }
            }
            "-m" | "-f" => {
                i += 1;
            }
            s if s.starts_with('-') => {}
            spec => register_binding_spec(spec, state),
        }
        i += 1;
    }
    ExecFlow::Normal(status)
}

fn register_binding_spec(spec: &str, state: &mut ShellState) {
    let Some((lhs, rhs)) = spec.split_once(':') else {
        return;
    };
    let key = normalize_keyseq(lhs.trim().trim_matches('"').trim_matches('\''));
    let target = rhs.trim().trim_matches('"').trim_matches('\'');
    if !key.is_empty() && !target.is_empty() {
        state.key_bindings.insert(key, target.to_owned());
    }
}

fn normalize_keyseq(seq: &str) -> String {
    if let Some(ch) = seq.strip_prefix("\\C-") {
        format!("^{}", ch.to_ascii_lowercase())
    } else {
        seq.to_owned()
    }
}
