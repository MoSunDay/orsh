//! Dynamic variable scope stack supporting global + function `local` frames.

use std::collections::BTreeMap;

use crate::state::var::{apply_case_transform, FastHashMap, VarAttrs, VarEntry, VarValue};

/// Dynamic stack of variable frames (`frames[0]` is always global scope).
#[derive(Debug, Clone)]
pub struct ScopeStack {
    pub(crate) frames: Vec<FastHashMap<String, VarEntry>>,
}

impl Default for ScopeStack {
    fn default() -> Self {
        Self::new()
    }
}

impl ScopeStack {
    pub fn new() -> Self {
        Self {
            frames: vec![FastHashMap::with_capacity_and_hasher(
                64,
                Default::default(),
            )],
        }
    }

    pub fn push_frame(&mut self) {
        self.frames.push(FastHashMap::default());
    }

    pub fn pop_frame(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    pub fn is_local_in_top_frame(&self, name: &str) -> bool {
        self.frames.len() > 1 && self.frames.last().is_some_and(|f| f.contains_key(name))
    }

    /// Resolves `name` walking from innermost local scope down to global scope, following `nameref`.
    pub fn resolve_name<'a>(&'a self, mut name: &'a str) -> &'a str {
        for _ in 0..16 {
            if let Some(entry) = self.get_raw(name) {
                if entry.attrs.is_nameref() {
                    if let VarValue::Scalar(ref target) = entry.value {
                        if !target.is_empty() && target != name {
                            name = target.as_str();
                            continue;
                        }
                    }
                }
            }
            break;
        }
        name
    }

    #[inline]
    pub fn get_raw(&self, name: &str) -> Option<&VarEntry> {
        for frame in self.frames.iter().rev() {
            if let Some(entry) = frame.get(name) {
                return Some(entry);
            }
        }
        None
    }

    #[inline]
    pub fn get(&self, name: &str) -> Option<&VarEntry> {
        let first = self.get_raw(name)?;
        if !first.attrs.is_nameref() {
            return Some(first);
        }
        let target = self.resolve_name(name);
        self.get_raw(target)
    }

    pub(crate) fn find_frame_mut(&mut self, name: &str) -> Option<&mut VarEntry> {
        for frame in self.frames.iter_mut().rev() {
            if frame.contains_key(name) {
                return frame.get_mut(name);
            }
        }
        None
    }

    /// Sets a scalar variable in the nearest existing scope (or global if new).
    pub fn set_scalar(
        &mut self,
        name: &str,
        value: String,
        auto_export: bool,
    ) -> Result<(), String> {
        let target = self.resolve_name(name).to_owned();
        if let Some(entry) = self.find_frame_mut(&target) {
            if entry.attrs.is_readonly() {
                return Err(format!("{target}: readonly variable"));
            }
            if auto_export {
                entry.attrs.set(VarAttrs::EXPORTED);
            }
            match &mut entry.value {
                VarValue::Indexed(m) => {
                    let v = apply_case_transform(value, entry.attrs);
                    m.insert(0, v);
                }
                VarValue::Assoc(m) => {
                    let v = apply_case_transform(value, entry.attrs);
                    m.insert("0".to_owned(), v);
                }
                _ if entry.attrs.is_integer() => {
                    let n = value.trim().parse::<i64>().unwrap_or(0);
                    entry.value = VarValue::IntFast(n);
                }
                _ => {
                    let v = apply_case_transform(value, entry.attrs);
                    entry.value = VarValue::Scalar(v);
                }
            }
        } else {
            let mut attrs = VarAttrs::empty();
            if auto_export {
                attrs.set(VarAttrs::EXPORTED);
            }
            self.frames[0].insert(target.clone(), VarEntry::scalar(value, attrs));
        }
        if target == "PATH" {
            self.sync_path_array_from_env();
        }
        Ok(())
    }

    /// Fast-path integer update avoiding string allocation inside arithmetic hot loops.
    pub fn set_int_fast(&mut self, name: &str, num: i64, auto_export: bool) -> Result<(), String> {
        // Zero-allocation fast path when variable exists in nearest frame and is not a nameref.
        for frame in self.frames.iter_mut().rev() {
            if let Some(entry) = frame.get_mut(name) {
                if !entry.attrs.is_nameref() {
                    if entry.attrs.is_readonly() {
                        return Err(format!("{name}: readonly variable"));
                    }
                    if auto_export {
                        entry.attrs.set(VarAttrs::EXPORTED);
                    }
                    match &mut entry.value {
                        VarValue::Indexed(m) => {
                            m.insert(0, num.to_string());
                        }
                        VarValue::Assoc(m) => {
                            m.insert("0".to_owned(), num.to_string());
                        }
                        _ => {
                            entry.value = VarValue::IntFast(num);
                        }
                    }
                    return Ok(());
                }
                break;
            }
        }
        let target = self.resolve_name(name).to_owned();
        if let Some(entry) = self.find_frame_mut(&target) {
            if entry.attrs.is_readonly() {
                return Err(format!("{target}: readonly variable"));
            }
            if auto_export {
                entry.attrs.set(VarAttrs::EXPORTED);
            }
            entry.value = VarValue::IntFast(num);
        } else {
            let mut attrs = VarAttrs::empty();
            if auto_export {
                attrs.set(VarAttrs::EXPORTED);
            }
            self.frames[0].insert(target, VarEntry::int_fast(num, attrs));
        }
        Ok(())
    }

    /// Sets a local variable strictly inside the topmost scope frame.
    pub fn set_local(
        &mut self,
        name: &str,
        value: Option<VarValue>,
        add_attrs: VarAttrs,
    ) -> Result<(), String> {
        let top = self.frames.last_mut().expect("at least global frame");
        if let Some(existing) = top.get_mut(name) {
            if existing.attrs.is_readonly() && value.is_some() {
                return Err(format!("{name}: readonly variable"));
            }
            merge_attrs(&mut existing.attrs, add_attrs);
            if let Some(v) = value {
                existing.value = v;
            }
        } else {
            top.insert(
                name.to_owned(),
                VarEntry {
                    value: value.unwrap_or(VarValue::Unset),
                    attrs: add_attrs,
                },
            );
        }
        Ok(())
    }

    /// Declares or updates attributes in global (when `global == true`) or current scope.
    pub fn declare_var(
        &mut self,
        name: &str,
        value: Option<VarValue>,
        add_attrs: VarAttrs,
        remove_attrs: VarAttrs,
        global: bool,
    ) -> Result<(), String> {
        let frame_idx = if global || self.frames.len() == 1 {
            0
        } else {
            self.frames.len() - 1
        };
        let frame = &mut self.frames[frame_idx];
        let entry = frame
            .entry(name.to_owned())
            .or_insert_with(|| VarEntry::unset(VarAttrs::empty()));
        if entry.attrs.is_readonly() && (value.is_some() || remove_attrs.is_readonly()) {
            return Err(format!("{name}: readonly variable"));
        }
        merge_attrs(&mut entry.attrs, add_attrs);
        clear_attrs(&mut entry.attrs, remove_attrs);
        if let Some(v) = value {
            entry.value = match v {
                VarValue::Scalar(s) => VarValue::Scalar(apply_case_transform(s, entry.attrs)),
                other => other,
            };
        }
        if name == "path" {
            self.sync_env_from_path_array();
        } else if name == "PATH" {
            self.sync_path_array_from_env();
        }
        Ok(())
    }

    /// Unsets a variable from the nearest enclosing frame where it exists.
    pub fn unset_var(&mut self, name: &str) -> Result<(), String> {
        for frame in self.frames.iter_mut().rev() {
            if let Some(entry) = frame.get(name) {
                if entry.attrs.is_readonly() {
                    return Err(format!("unset: {name}: cannot unset: readonly variable"));
                }
                frame.remove(name);
                return Ok(());
            }
        }
        Ok(())
    }

    /// Collects effective `(name, entry)` view across all frames (inner overrides outer).
    pub fn merged_entries(&self) -> BTreeMap<&str, &VarEntry> {
        let mut out = BTreeMap::new();
        for frame in &self.frames {
            for (k, v) in frame {
                out.insert(k.as_str(), v);
            }
        }
        out
    }
}

fn merge_attrs(dst: &mut VarAttrs, add: VarAttrs) {
    for bit in [
        VarAttrs::EXPORTED,
        VarAttrs::READONLY,
        VarAttrs::INTEGER,
        VarAttrs::LOWERCASE,
        VarAttrs::UPPERCASE,
        VarAttrs::NAMEREF,
        VarAttrs::UNIQUE,
    ] {
        if add.has(bit) {
            dst.set(bit);
        }
    }
}

fn clear_attrs(dst: &mut VarAttrs, rem: VarAttrs) {
    for bit in [
        VarAttrs::EXPORTED,
        VarAttrs::INTEGER,
        VarAttrs::LOWERCASE,
        VarAttrs::UPPERCASE,
        VarAttrs::NAMEREF,
        VarAttrs::UNIQUE,
    ] {
        if rem.has(bit) {
            dst.clear(bit);
        }
    }
}
