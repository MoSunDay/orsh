//! Execution of scalar, indexed-array, and associative-array AST assignments.

use std::collections::BTreeMap;

use crate::arith::eval_arith;
use crate::ast::{ArrayItem, AssignValue, Assignment};
use crate::exec::{exec_expand_nosplit, exec_expand_words};
use crate::state::var::VarValue;
use crate::state::ShellState;
use crate::sys::fd::close_fd;

/// Applies a single AST `Assignment` (`x=1`, `x+=1`, `a[i]=v`, `a=(...)`) to `state`.
pub fn apply_assignment(assign: &Assignment, state: &mut ShellState) -> Result<(), String> {
    let is_int = state
        .scopes
        .get(&assign.name)
        .is_some_and(|e| e.attrs.is_integer());

    match &assign.value {
        AssignValue::Invalid(msg) => Err(msg.clone()),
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
                if is_int {
                    let rhs_num = eval_arith(&val, state)?;
                    let final_num = if assign.append {
                        let old_s = read_elem_str(&assign.name, &key_exp, idx_num, is_assoc, state);
                        let old_n = if old_s.is_empty() {
                            0
                        } else {
                            eval_arith(&old_s, state)?
                        };
                        old_n.wrapping_add(rhs_num)
                    } else {
                        rhs_num
                    };
                    return state.scopes.set_array_elem(
                        &assign.name,
                        &key_exp,
                        idx_num,
                        final_num.to_string(),
                        false,
                    );
                }
                return state.scopes.set_array_elem(
                    &assign.name,
                    &key_exp,
                    idx_num,
                    val,
                    assign.append,
                );
            }

            if assign.append {
                if is_int {
                    let old_s = state.get_var_str(&assign.name).unwrap_or_default();
                    let cur = if old_s.is_empty() {
                        0
                    } else {
                        eval_arith(&old_s, state)?
                    };
                    let add = eval_arith(&val, state)?;
                    return state.set_int_fast(&assign.name, cur.wrapping_add(add));
                }
                let mut cur = state.get_var_str(&assign.name).unwrap_or_default();
                cur.push_str(&val);
                return state.set_var(&assign.name, cur);
            }
            if is_int {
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
                        Some(VarValue::Assoc(BTreeMap::new())),
                        crate::state::var::VarAttrs::empty(),
                        crate::state::var::VarAttrs::empty(),
                        false,
                    )?;
                }
                for item in items {
                    if let ArrayItem::Keyed { key, value, append } = item {
                        let k = exec_expand_nosplit(key, state)?;
                        let v = exec_expand_nosplit(value, state)?;
                        if is_int {
                            let rhs_n = eval_arith(&v, state)?;
                            let final_n = if *append {
                                let old = read_elem_str(&assign.name, &k, None, true, state);
                                let old_n = if old.is_empty() {
                                    0
                                } else {
                                    eval_arith(&old, state)?
                                };
                                old_n.wrapping_add(rhs_n)
                            } else {
                                rhs_n
                            };
                            state.scopes.set_array_elem(
                                &assign.name,
                                &k,
                                None,
                                final_n.to_string(),
                                false,
                            )?;
                        } else {
                            state
                                .scopes
                                .set_array_elem(&assign.name, &k, None, v, *append)?;
                        }
                    }
                }
                return Ok(());
            }

            let mut cur_map = if assign.append {
                match state.scopes.get(&assign.name).map(|e| &e.value) {
                    Some(VarValue::Indexed(m)) => m.clone(),
                    Some(VarValue::Scalar(s)) => BTreeMap::from([(0, s.clone())]),
                    Some(VarValue::IntFast(n)) => BTreeMap::from([(0, n.to_string())]),
                    _ => BTreeMap::new(),
                }
            } else {
                BTreeMap::new()
            };
            let mut next_idx = cur_map.keys().next_back().map(|k| k + 1).unwrap_or(0);

            for item in items {
                match item {
                    ArrayItem::Keyed { key, value, append } => {
                        let k_str = exec_expand_nosplit(key, state)?;
                        let idx = eval_arith(&k_str, state)?.max(0) as usize;
                        let v_raw = exec_expand_nosplit(value, state)?;
                        let final_v = if is_int {
                            let rhs_n = eval_arith(&v_raw, state)?;
                            if *append {
                                let old = cur_map.get(&idx).map(String::as_str).unwrap_or("");
                                let old_n = if old.is_empty() {
                                    0
                                } else {
                                    eval_arith(old, state)?
                                };
                                old_n.wrapping_add(rhs_n).to_string()
                            } else {
                                rhs_n.to_string()
                            }
                        } else if *append {
                            let mut s = cur_map.get(&idx).cloned().unwrap_or_default();
                            s.push_str(&v_raw);
                            s
                        } else {
                            v_raw
                        };
                        cur_map.insert(idx, final_v);
                        next_idx = idx + 1;
                    }
                    ArrayItem::Word(w) => {
                        if assign.name == "path" && (w == "$path" || w == "${path}") {
                            for seg in expand_tied_path_elems(state) {
                                cur_map.insert(next_idx, seg);
                                next_idx += 1;
                            }
                            continue;
                        }
                        let (ws, fds) = exec_expand_words(std::slice::from_ref(w), state)?;
                        for fd in fds {
                            close_fd(fd);
                        }
                        for ew in ws {
                            let val = if is_int {
                                eval_arith(&ew, state)?.to_string()
                            } else {
                                ew
                            };
                            cur_map.insert(next_idx, val);
                            next_idx += 1;
                        }
                    }
                }
            }
            let final_items: Vec<(Option<usize>, String)> =
                cur_map.into_iter().map(|(k, v)| (Some(k), v)).collect();
            state.scopes.set_indexed_array(
                &assign.name,
                final_items,
                false,
                state.options.allexport,
            )
        }
    }
}

fn read_elem_str(
    name: &str,
    key: &str,
    idx_num: Option<i64>,
    is_assoc: bool,
    state: &ShellState,
) -> String {
    let Some(entry) = state.scopes.get(name) else {
        return String::new();
    };
    if is_assoc {
        entry.get_assoc(key).unwrap_or("").to_owned()
    } else {
        entry
            .get_indexed(idx_num.unwrap_or(0))
            .map(|c| c.into_owned())
            .unwrap_or_default()
    }
}

fn expand_tied_path_elems(state: &ShellState) -> Vec<String> {
    if let Some(entry) = state.scopes.get("path") {
        if let VarValue::Indexed(ref m) = entry.value {
            return m.values().cloned().collect();
        }
    }
    if let Some(p) = state.get_var_str("PATH") {
        return p
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    Vec::new()
}
