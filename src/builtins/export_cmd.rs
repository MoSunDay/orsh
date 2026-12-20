//! `export` (variables & `-f` functions), `declare -f`/`-F`, and inline declaration array literals.

use std::collections::BTreeMap;
use std::io::Write;

use crate::arith::eval_arith;
use crate::builtins::vars::{apply_decl_item, print_declared_vars};
use crate::exec::ExecFlow;
use crate::state::var::{VarAttrs, VarValue};
use crate::state::ShellState;

pub fn cmd_export(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut unexport = false;
    let mut print_mode = false;
    let mut func_mode = false;
    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        if a == "--" {
            idx += 1;
            break;
        }
        if a.starts_with('-') && a.len() > 1 && a[1..].chars().all(|c| matches!(c, 'n' | 'p' | 'f'))
        {
            for c in a[1..].chars() {
                match c {
                    'n' => unexport = true,
                    'p' => print_mode = true,
                    'f' => func_mode = true,
                    _ => {}
                }
            }
            idx += 1;
        } else {
            break;
        }
    }
    if func_mode {
        return export_functions(&args[idx..], unexport, print_mode, state);
    }
    if print_mode || (idx >= args.len() && !unexport) {
        return print_declared_vars(
            &args[idx..],
            VarAttrs::from_bits(VarAttrs::EXPORTED),
            false,
            false,
            state,
        );
    }
    let (add, rem) = if unexport {
        (VarAttrs::empty(), VarAttrs::from_bits(VarAttrs::EXPORTED))
    } else {
        (VarAttrs::from_bits(VarAttrs::EXPORTED), VarAttrs::empty())
    };
    let mut status = 0;
    for raw in &args[idx..] {
        if let Err(e) = apply_decl_item(raw, add, rem, false, false, true, state) {
            let _ = writeln!(std::io::stderr(), "orsh: export: {e}");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

fn export_functions(
    targets: &[String],
    unexport: bool,
    print_mode: bool,
    state: &mut ShellState,
) -> ExecFlow {
    if print_mode || (targets.is_empty() && !unexport) {
        let mut out = std::io::stdout().lock();
        let mut names: Vec<&String> = state.exported_functions.iter().collect();
        names.sort();
        for name in names {
            if targets.is_empty() || targets.iter().any(|t| t == name) {
                if let Some(body) = state.functions.get(name) {
                    let _ = writeln!(out, "{}", crate::ast::fmt::format_func_def(name, body));
                    let _ = writeln!(out, "declare -fx {name}");
                }
            }
        }
        return ExecFlow::Normal(0);
    }
    let mut status = 0;
    for name in targets {
        if unexport {
            state.exported_functions.remove(name);
        } else if state.functions.contains_key(name) {
            state.exported_functions.insert(name.clone());
        } else {
            let _ = writeln!(std::io::stderr(), "orsh: export: {name}: not a function");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

pub fn handle_declare_funcs(
    targets: &[String],
    exported: bool,
    print_mode: bool,
    names_only: bool,
    state: &mut ShellState,
) -> ExecFlow {
    if exported && !targets.is_empty() && !print_mode && !names_only {
        let mut status = 0;
        for t in targets {
            if state.functions.contains_key(t) {
                state.exported_functions.insert(t.clone());
            } else {
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }
    let mut out = std::io::stdout().lock();
    let mut names: Vec<&String> = state.functions.keys().collect();
    names.sort();
    let list: Vec<&str> = if targets.is_empty() {
        names.iter().map(|s| s.as_str()).collect()
    } else {
        targets.iter().map(String::as_str).collect()
    };
    let mut status = 0;
    for name in list {
        if let Some(body) = state.functions.get(name) {
            if names_only {
                if targets.is_empty() {
                    let _ = writeln!(out, "declare -f {name}");
                } else {
                    let _ = writeln!(out, "{name}");
                }
            } else {
                let _ = writeln!(out, "{}", crate::ast::fmt::format_func_def(name, body));
            }
        } else {
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

/// Parses an inline `name=(...)` / `name+=(...)` declaration literal for `declare`/`readonly`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_decl_array_literal(
    name: &str,
    inner: &str,
    append: bool,
    make_assoc: bool,
    eff_int: bool,
    add: VarAttrs,
    rem: VarAttrs,
    global: bool,
    state: &mut ShellState,
) -> Result<(), String> {
    if make_assoc || state.scopes.get(name).is_some_and(|e| e.is_assoc()) {
        let mut map = if append {
            match state.scopes.get(name).map(|e| &e.value) {
                Some(VarValue::Assoc(m)) => m.clone(),
                _ => BTreeMap::new(),
            }
        } else {
            BTreeMap::new()
        };
        for tok in inner.split_whitespace() {
            if let Some(rest) = tok.strip_prefix('[') {
                if let Some((k, v)) = rest.split_once("]+=") {
                    let val = strip_quotes(v);
                    map.entry(k.to_owned()).or_default().push_str(&val);
                } else if let Some((k, v)) = rest.split_once("]=") {
                    map.insert(k.to_owned(), strip_quotes(v));
                }
            }
        }
        return state
            .scopes
            .declare_var(name, Some(VarValue::Assoc(map)), add, rem, global);
    }

    let mut map = if append {
        match state.scopes.get(name).map(|e| &e.value) {
            Some(VarValue::Indexed(m)) => m.clone(),
            _ => BTreeMap::new(),
        }
    } else {
        BTreeMap::new()
    };
    let mut next_idx = map.keys().next_back().map(|k| k + 1).unwrap_or(0);
    for w in inner.split_whitespace() {
        if let Some(rest) = w.strip_prefix('[') {
            if let Some((k, v)) = rest.split_once("]+=") {
                let idx = eval_arith(k, state)?.max(0) as usize;
                let val = strip_quotes(v);
                if eff_int {
                    let cur = map
                        .get(&idx)
                        .and_then(|s| eval_arith(s, state).ok())
                        .unwrap_or(0);
                    map.insert(idx, cur.wrapping_add(eval_arith(&val, state)?).to_string());
                } else {
                    map.entry(idx).or_default().push_str(&val);
                }
                next_idx = idx + 1;
                continue;
            }
            if let Some((k, v)) = rest.split_once("]=") {
                let idx = eval_arith(k, state)?.max(0) as usize;
                let val = strip_quotes(v);
                let fv = if eff_int {
                    eval_arith(&val, state)?.to_string()
                } else {
                    val
                };
                map.insert(idx, fv);
                next_idx = idx + 1;
                continue;
            }
        }
        let val = strip_quotes(w);
        let fv = if eff_int {
            eval_arith(&val, state)?.to_string()
        } else {
            val
        };
        map.insert(next_idx, fv);
        next_idx += 1;
    }
    state
        .scopes
        .declare_var(name, Some(VarValue::Indexed(map)), add, rem, global)
}

fn strip_quotes(s: &str) -> String {
    if (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
        || (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_owned()
    } else {
        s.to_owned()
    }
}
