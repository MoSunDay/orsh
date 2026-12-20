//! Array mutation and Zsh `path`/`PATH` synchronization operations on `ScopeStack`.

use std::collections::BTreeMap;

use crate::state::scope::ScopeStack;
use crate::state::var::{dedup_preserve_order, resolve_indexed_key, VarAttrs, VarEntry, VarValue};

impl ScopeStack {
    /// Sets an entire indexed array (or appends when `append == true`).
    pub fn set_indexed_array(
        &mut self,
        name: &str,
        items: Vec<(Option<usize>, String)>,
        append: bool,
        auto_export: bool,
    ) -> Result<(), String> {
        let target = self.resolve_name(name).to_owned();
        if let Some(e) = self.get_raw(&target) {
            if e.attrs.is_readonly() {
                return Err(format!("{target}: readonly variable"));
            }
        }
        let is_unique = self.get_raw(&target).is_some_and(|e| e.attrs.is_unique());
        let mut map = if append {
            match self.get_raw(&target).map(|e| &e.value) {
                Some(VarValue::Indexed(m)) => m.clone(),
                Some(VarValue::Scalar(s)) => BTreeMap::from([(0, s.clone())]),
                Some(VarValue::IntFast(n)) => BTreeMap::from([(0, n.to_string())]),
                _ => BTreeMap::new(),
            }
        } else {
            BTreeMap::new()
        };
        let mut next_idx = map.keys().next_back().map(|k| k + 1).unwrap_or(0);
        for (explicit_idx, val) in items {
            let idx = explicit_idx.unwrap_or(next_idx);
            map.insert(idx, val);
            next_idx = idx + 1;
        }
        if is_unique {
            let deduped = dedup_preserve_order(map.into_values().collect());
            map = deduped.into_iter().enumerate().collect();
        }
        if let Some(entry) = self.find_frame_mut(&target) {
            if auto_export {
                entry.attrs.set(VarAttrs::EXPORTED);
            }
            entry.value = VarValue::Indexed(map);
        } else {
            let mut attrs = VarAttrs::empty();
            if auto_export {
                attrs.set(VarAttrs::EXPORTED);
            }
            self.frames[0].insert(
                target.clone(),
                VarEntry {
                    value: VarValue::Indexed(map),
                    attrs,
                },
            );
        }
        if target == "path" {
            self.sync_env_from_path_array();
        }
        Ok(())
    }

    /// Sets one element of an indexed or associative array.
    pub fn set_array_elem(
        &mut self,
        name: &str,
        key: &str,
        idx_num: Option<i64>,
        val: String,
        append: bool,
    ) -> Result<(), String> {
        let target = self.resolve_name(name).to_owned();
        if let Some(entry) = self.find_frame_mut(&target) {
            if entry.attrs.is_readonly() {
                return Err(format!("{target}: readonly variable"));
            }
            match &mut entry.value {
                VarValue::Assoc(m) => {
                    if append {
                        m.entry(key.to_owned()).or_default().push_str(&val);
                    } else {
                        m.insert(key.to_owned(), val);
                    }
                    return Ok(());
                }
                VarValue::Indexed(m) => {
                    let i = idx_num.unwrap_or(0);
                    let pos = resolve_indexed_key(m, i)
                        .ok_or_else(|| format!("{target}: bad array subscript"))?;
                    if append {
                        m.entry(pos).or_default().push_str(&val);
                    } else {
                        m.insert(pos, val);
                    }
                    return Ok(());
                }
                _ => {
                    let mut m = BTreeMap::new();
                    if let Some(old) = entry.as_scalar_cow() {
                        m.insert(0, old.into_owned());
                    }
                    let pos = idx_num.unwrap_or(0).max(0) as usize;
                    if append {
                        m.entry(pos).or_default().push_str(&val);
                    } else {
                        m.insert(pos, val);
                    }
                    entry.value = VarValue::Indexed(m);
                    return Ok(());
                }
            }
        }
        let pos = idx_num.unwrap_or(0).max(0) as usize;
        let map = BTreeMap::from([(pos, val)]);
        self.frames[0].insert(
            target,
            VarEntry {
                value: VarValue::Indexed(map),
                attrs: VarAttrs::empty(),
            },
        );
        Ok(())
    }

    /// Unsets a single element of an indexed or associative array.
    pub fn unset_elem(
        &mut self,
        name: &str,
        key: &str,
        idx_num: Option<i64>,
    ) -> Result<(), String> {
        let target = self.resolve_name(name).to_owned();
        if let Some(entry) = self.find_frame_mut(&target) {
            if entry.attrs.is_readonly() {
                return Err(format!("unset: {target}: cannot unset: readonly variable"));
            }
            match &mut entry.value {
                VarValue::Assoc(m) => {
                    m.remove(key);
                }
                VarValue::Indexed(m) => {
                    if let Some(i) = idx_num.and_then(|n| resolve_indexed_key(m, n)) {
                        m.remove(&i);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Synchronizes `$PATH` string from Zsh-compatible `path` array (respecting `-U` dedup).
    pub(crate) fn sync_env_from_path_array(&mut self) {
        let Some(entry) = self.get_raw("path") else {
            return;
        };
        let mut elems = entry.all_elements();
        if entry.attrs.is_unique() {
            elems = dedup_preserve_order(elems);
            if let Some(e) = self.find_frame_mut("path") {
                e.value = VarValue::Indexed(elems.iter().cloned().enumerate().collect());
            }
        }
        let joined = elems.join(":");
        if let Some(pe) = self.find_frame_mut("PATH") {
            pe.value = VarValue::Scalar(joined);
        } else {
            let mut attrs = VarAttrs::empty();
            attrs.set(VarAttrs::EXPORTED);
            self.frames[0].insert("PATH".to_owned(), VarEntry::scalar(joined, attrs));
        }
    }

    /// Synchronizes Zsh-compatible `path` array from `$PATH`.
    pub(crate) fn sync_path_array_from_env(&mut self) {
        let Some(path_str) = self
            .get_raw("PATH")
            .and_then(|e| e.as_scalar_cow())
            .map(|c| c.into_owned())
        else {
            return;
        };
        let is_unique = self.get_raw("path").is_some_and(|e| e.attrs.is_unique());
        let mut parts: Vec<String> = path_str
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if is_unique {
            parts = dedup_preserve_order(parts);
            let joined = parts.join(":");
            if let Some(pe) = self.find_frame_mut("PATH") {
                pe.value = VarValue::Scalar(joined);
            }
        }
        let map: BTreeMap<usize, String> = parts.into_iter().enumerate().collect();
        if let Some(arr) = self.find_frame_mut("path") {
            arr.value = VarValue::Indexed(map);
        } else {
            self.frames[0].insert(
                "path".to_owned(),
                VarEntry {
                    value: VarValue::Indexed(map),
                    attrs: VarAttrs::empty(),
                },
            );
        }
    }
}
