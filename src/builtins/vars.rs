//! Variable declaration and alias builtins (`declare`/`typeset`, `local`, `export`, `readonly`,
//! `unset`, `let`, `alias`, `unalias`).

use std::collections::BTreeMap;
use std::io::Write;

use crate::arith::eval_arith;
use crate::exec::ExecFlow;
use crate::expand::split::shell_quote;
use crate::parser::cmd::split_assignment;
use crate::state::var::{VarAttrs, VarEntry, VarValue};
use crate::state::ShellState;

pub fn cmd_export(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut unexport = false;
    let mut print_mode = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-n" => unexport = true,
            "-p" => print_mode = true,
            "-f" => {}
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
        idx += 1;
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

pub fn cmd_declare(
    args: &[String],
    state: &mut ShellState,
    default_attrs: VarAttrs,
    force_local: bool,
    force_global: bool,
) -> ExecFlow {
    let mut add = default_attrs;
    let mut rem = VarAttrs::empty();
    let mut make_indexed = false;
    let mut make_assoc = false;
    let mut print_mode = false;
    let mut func_only = false;
    let mut global = force_global;

    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        if a == "--" {
            idx += 1;
            break;
        }
        if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
            let is_add = a.starts_with('-');
            let mut valid = true;
            for ch in a[1..].chars() {
                match ch {
                    'a' => make_indexed = is_add,
                    'A' => make_assoc = is_add,
                    'i' => toggle_attr(&mut add, &mut rem, VarAttrs::INTEGER, is_add),
                    'r' => toggle_attr(&mut add, &mut rem, VarAttrs::READONLY, is_add),
                    'x' => toggle_attr(&mut add, &mut rem, VarAttrs::EXPORTED, is_add),
                    'l' => toggle_attr(&mut add, &mut rem, VarAttrs::LOWERCASE, is_add),
                    'u' => toggle_attr(&mut add, &mut rem, VarAttrs::UPPERCASE, is_add),
                    'n' => toggle_attr(&mut add, &mut rem, VarAttrs::NAMEREF, is_add),
                    'U' => toggle_attr(&mut add, &mut rem, VarAttrs::UNIQUE, is_add),
                    'g' => global = is_add,
                    'p' => print_mode = true,
                    'f' | 'F' => func_only = true,
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                idx += 1;
                continue;
            }
        }
        break;
    }

    let targets = &args[idx..];
    if func_only {
        let mut out = std::io::stdout().lock();
        for name in state.functions.keys() {
            if targets.is_empty() || targets.iter().any(|t| t == name) {
                let _ = writeln!(out, "declare -f {name}");
            }
        }
        return ExecFlow::Normal(0);
    }

    if (print_mode || targets.is_empty()) && !force_local {
        return print_declared_vars(targets, add, make_indexed, make_assoc, state);
    }

    let use_global = if force_local {
        false
    } else if global {
        true
    } else {
        state.scopes.depth() == 1
    };

    let mut status = 0;
    for raw in targets {
        if let Err(e) = apply_decl_item(raw, add, rem, make_indexed, make_assoc, use_global, state)
        {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            status = 1;
        }
    }
    ExecFlow::Normal(status)
}

fn toggle_attr(add: &mut VarAttrs, rem: &mut VarAttrs, bit: u16, is_add: bool) {
    if is_add {
        add.set(bit);
    } else {
        rem.set(bit);
    }
}

fn apply_decl_item(
    raw: &str,
    add: VarAttrs,
    rem: VarAttrs,
    make_indexed: bool,
    make_assoc: bool,
    global: bool,
    state: &mut ShellState,
) -> Result<(), String> {
    if let Some((name, _idx, append, rhs)) = split_assignment(raw) {
        // Inline array literal: `arr=(a b c)`
        if rhs.starts_with('(') && rhs.ends_with(')') {
            let inner = &rhs[1..rhs.len() - 1];
            if make_assoc {
                let mut map = BTreeMap::new();
                for tok in inner.split_whitespace() {
                    if let Some(rest) = tok.strip_prefix('[') {
                        if let Some((k, v)) = rest.split_once("]=") {
                            map.insert(k.to_owned(), strip_outer_quotes(v));
                        }
                    }
                }
                return state.scopes.declare_var(
                    &name,
                    Some(VarValue::Assoc(map)),
                    add,
                    rem,
                    global,
                );
            }
            let items: Vec<(Option<usize>, String)> = inner
                .split_whitespace()
                .map(|w| (None, strip_outer_quotes(w)))
                .collect();
            state.scopes.declare_var(&name, None, add, rem, global)?;
            return state
                .scopes
                .set_indexed_array(&name, items, append, add.is_exported());
        }

        let val = if add.is_integer() {
            let n = eval_arith(&rhs, state)?;
            if append {
                let cur = state.get_int_fast(&name).unwrap_or(0);
                VarValue::IntFast(cur.wrapping_add(n))
            } else {
                VarValue::IntFast(n)
            }
        } else if append {
            let mut cur = state.get_var_str(&name).unwrap_or_default();
            cur.push_str(&rhs);
            VarValue::Scalar(cur)
        } else {
            VarValue::Scalar(rhs)
        };
        return state.scopes.declare_var(&name, Some(val), add, rem, global);
    }

    let init_val = if make_assoc {
        Some(VarValue::Assoc(BTreeMap::new()))
    } else if make_indexed {
        if state.scopes.get(raw).is_none() {
            Some(VarValue::Indexed(BTreeMap::new()))
        } else {
            None
        }
    } else {
        None
    };
    state.scopes.declare_var(raw, init_val, add, rem, global)
}

fn strip_outer_quotes(s: &str) -> String {
    if (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
        || (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_owned()
    } else {
        s.to_owned()
    }
}

fn print_declared_vars(
    targets: &[String],
    filter: VarAttrs,
    only_indexed: bool,
    only_assoc: bool,
    state: &ShellState,
) -> ExecFlow {
    let mut out = std::io::stdout().lock();
    let merged = state.scopes.merged_entries();
    let mut status = 0;

    if !targets.is_empty() {
        for t in targets {
            if let Some(e) = merged.get(t.as_str()) {
                print_one_var(&mut out, t, e);
            } else {
                let _ = writeln!(std::io::stderr(), "orsh: declare: {t}: not found");
                status = 1;
            }
        }
        return ExecFlow::Normal(status);
    }

    for (name, entry) in merged {
        if filter.is_exported() && !entry.attrs.is_exported() {
            continue;
        }
        if filter.is_readonly() && !entry.attrs.is_readonly() {
            continue;
        }
        if only_indexed && !entry.is_indexed() {
            continue;
        }
        if only_assoc && !entry.is_assoc() {
            continue;
        }
        print_one_var(&mut out, name, entry);
    }
    ExecFlow::Normal(0)
}

fn print_one_var(out: &mut impl Write, name: &str, entry: &VarEntry) {
    let flags = entry.attrs.flag_chars(entry.is_indexed(), entry.is_assoc());
    match &entry.value {
        VarValue::Unset => {
            let _ = writeln!(out, "declare -{flags} {name}");
        }
        VarValue::Scalar(s) => {
            let _ = writeln!(out, "declare -{flags} {name}={}", shell_quote(s));
        }
        VarValue::IntFast(n) => {
            let _ = writeln!(out, "declare -{flags} {name}=\"{n}\"");
        }
        VarValue::Indexed(m) => {
            let parts: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("[{k}]={}", shell_quote(v)))
                .collect();
            let _ = writeln!(out, "declare -{flags} {name}=({})", parts.join(" "));
        }
        VarValue::Assoc(m) => {
            let parts: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("[{}]={}", shell_quote(k), shell_quote(v)))
                .collect();
            let _ = writeln!(out, "declare -{flags} {name}=({})", parts.join(" "));
        }
    }
}

pub fn cmd_unset(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut only_funcs = false;
    let mut only_vars = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-f" => only_funcs = true,
            "-v" => only_vars = true,
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
        idx += 1;
    }
    let mut status = 0;
    for target in &args[idx..] {
        if only_funcs {
            state.functions.remove(target);
            continue;
        }
        if let Some((name, rest)) = target.split_once('[') {
            if let Some(sub) = rest.strip_suffix(']') {
                let is_assoc = state.scopes.get(name).is_some_and(|e| e.is_assoc());
                let idx_num = if is_assoc {
                    None
                } else {
                    eval_arith(sub, state).ok()
                };
                if let Err(e) = state.scopes.unset_elem(name, sub, idx_num) {
                    let _ = writeln!(std::io::stderr(), "orsh: {e}");
                    status = 1;
                }
                continue;
            }
        }
        if let Err(e) = state.scopes.unset_var(target) {
            let _ = writeln!(std::io::stderr(), "orsh: {e}");
            status = 1;
            continue;
        }
        if !only_vars && state.scopes.get(target).is_none() {
            state.functions.remove(target);
        }
    }
    ExecFlow::Normal(status)
}
