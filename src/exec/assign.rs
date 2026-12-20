//! Execution of scalar, indexed-array, and associative-array AST assignments.

use crate::arith::eval_arith;
use crate::ast::{ArrayItem, AssignValue, Assignment};
use crate::exec::{exec_expand_nosplit, exec_expand_words};
use crate::state::ShellState;
use crate::sys::fd::close_fd;

/// Applies a single AST `Assignment` (`x=1`, `x+=1`, `a[i]=v`, `a=(...)`) to `state`.
pub fn apply_assignment(assign: &Assignment, state: &mut ShellState) -> Result<(), String> {
    match &assign.value {
        AssignValue::Scalar(rhs) => {
            let val = exec_expand_nosplit(rhs, state)?;

            if let Some(ref idx_raw) = assign.index {
                let is_assoc = state.scopes.get(&assign.name).is_some_and(|e| e.is_assoc());
                let key_exp = exec_expand_nosplit(idx_raw, state)?;
                let idx_num = if is_assoc {
                    None
                } else {
                    Some(eval_arith(&key_exp, state)?)
                };
                return state.scopes.set_array_elem(
                    &assign.name,
                    &key_exp,
                    idx_num,
                    val,
                    assign.append,
                );
            }

            if assign.append {
                let is_int = state
                    .scopes
                    .get(&assign.name)
                    .is_some_and(|e| e.attrs.is_integer());
                if is_int {
                    let cur = state.get_int_fast(&assign.name).unwrap_or(0);
                    let add = eval_arith(&val, state)?;
                    return state.set_int_fast(&assign.name, cur.wrapping_add(add));
                }
                let mut cur = state.get_var_str(&assign.name).unwrap_or_default();
                cur.push_str(&val);
                return state.set_var(&assign.name, cur);
            }
            if state
                .scopes
                .get(&assign.name)
                .is_some_and(|e| e.attrs.is_integer())
            {
                let n = eval_arith(&val, state)?;
                return state.set_int_fast(&assign.name, n);
            }
            state.set_var(&assign.name, val)
        }
        AssignValue::Array(items) => {
            let is_assoc = state.scopes.get(&assign.name).is_some_and(|e| e.is_assoc());
            if is_assoc {
                if !assign.append {
                    state.scopes.declare_var(
                        &assign.name,
                        Some(crate::state::var::VarValue::Assoc(Default::default())),
                        crate::state::var::VarAttrs::empty(),
                        crate::state::var::VarAttrs::empty(),
                        false,
                    )?;
                }
                for item in items {
                    if let ArrayItem::Keyed { key, value } = item {
                        let k = exec_expand_nosplit(key, state)?;
                        let v = exec_expand_nosplit(value, state)?;
                        state
                            .scopes
                            .set_array_elem(&assign.name, &k, None, v, false)?;
                    }
                }
                return Ok(());
            }

            let mut expanded_items: Vec<(Option<usize>, String)> = Vec::new();
            for item in items {
                match item {
                    ArrayItem::Keyed { key, value } => {
                        let k_str = exec_expand_nosplit(key, state)?;
                        let idx = eval_arith(&k_str, state)?.max(0) as usize;
                        let v = exec_expand_nosplit(value, state)?;
                        expanded_items.push((Some(idx), v));
                    }
                    ArrayItem::Word(w) => {
                        if assign.name == "path" && (w == "$path" || w == "${path}") {
                            if let Some(entry) = state.scopes.get("path") {
                                if let crate::state::var::VarValue::Indexed(ref m) = entry.value {
                                    for v in m.values() {
                                        expanded_items.push((None, v.clone()));
                                    }
                                    continue;
                                }
                            }
                            if let Some(p) = state.get_var_str("PATH") {
                                for seg in p.split(':').filter(|s| !s.is_empty()) {
                                    expanded_items.push((None, seg.to_owned()));
                                }
                            }
                            continue;
                        }
                        let (ws, fds) = exec_expand_words(std::slice::from_ref(w), state)?;
                        for fd in fds {
                            close_fd(fd);
                        }
                        for ew in ws {
                            expanded_items.push((None, ew));
                        }
                    }
                }
            }
            state.scopes.set_indexed_array(
                &assign.name,
                expanded_items,
                assign.append,
                state.options.allexport,
            )
        }
    }
}
