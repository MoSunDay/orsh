//! Variable storage types: scalar, fast 64-bit integer slot, sparse indexed & associative arrays.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

/// Ultra-fast non-cryptographic FxHash for internal shell variable/command tables (zero deps).
#[derive(Default)]
pub struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut h = self.0;
        let mut i = 0;
        while i + 8 <= bytes.len() {
            let word = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
            h = (h.rotate_left(5) ^ word).wrapping_mul(K);
            i += 8;
        }
        while i < bytes.len() {
            h = (h.rotate_left(5) ^ (bytes[i] as u64)).wrapping_mul(K);
            i += 1;
        }
        self.0 = h;
    }
}

pub type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// Bitflag attributes on a shell variable (aligned with Bash `declare` + Zsh `typeset -U`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VarAttrs(u16);

impl VarAttrs {
    pub const EXPORTED: u16 = 1 << 0;
    pub const READONLY: u16 = 1 << 1;
    pub const INTEGER: u16 = 1 << 2;
    pub const LOWERCASE: u16 = 1 << 3;
    pub const UPPERCASE: u16 = 1 << 4;
    pub const NAMEREF: u16 = 1 << 5;
    pub const UNIQUE: u16 = 1 << 6;

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn has(self, bit: u16) -> bool {
        (self.0 & bit) != 0
    }

    pub fn set(&mut self, bit: u16) {
        self.0 |= bit;
    }

    pub fn clear(&mut self, bit: u16) {
        self.0 &= !bit;
    }

    pub fn is_exported(self) -> bool {
        self.has(Self::EXPORTED)
    }

    pub fn is_readonly(self) -> bool {
        self.has(Self::READONLY)
    }

    pub fn is_integer(self) -> bool {
        self.has(Self::INTEGER)
    }

    pub fn is_nameref(self) -> bool {
        self.has(Self::NAMEREF)
    }

    pub fn is_unique(self) -> bool {
        self.has(Self::UNIQUE)
    }

    /// Formats `declare -...` attribute flag string.
    pub fn flag_chars(self, is_indexed: bool, is_assoc: bool) -> String {
        let mut s = String::new();
        if is_indexed {
            s.push('a');
        }
        if is_assoc {
            s.push('A');
        }
        if self.is_integer() {
            s.push('i');
        }
        if self.has(Self::LOWERCASE) {
            s.push('l');
        }
        if self.is_nameref() {
            s.push('n');
        }
        if self.is_readonly() {
            s.push('r');
        }
        if self.has(Self::UPPERCASE) {
            s.push('u');
        }
        if self.is_exported() {
            s.push('x');
        }
        if s.is_empty() {
            s.push('-');
        }
        s
    }
}

/// Value stored inside a shell variable entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarValue {
    /// Unset variable placeholder carrying attributes (e.g. `declare -r x` before assignment).
    Unset,
    Scalar(String),
    /// Fast unboxed 64-bit integer slot avoiding string churn inside arithmetic loops.
    IntFast(i64),
    Indexed(BTreeMap<usize, String>),
    Assoc(BTreeMap<String, String>),
}

/// Variable entry pairing value with attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarEntry {
    pub value: VarValue,
    pub attrs: VarAttrs,
}

impl VarEntry {
    pub fn scalar(val: String, attrs: VarAttrs) -> Self {
        let v = apply_case_transform(val, attrs);
        Self {
            value: VarValue::Scalar(v),
            attrs,
        }
    }

    pub fn int_fast(n: i64, attrs: VarAttrs) -> Self {
        Self {
            value: VarValue::IntFast(n),
            attrs,
        }
    }

    pub fn unset(attrs: VarAttrs) -> Self {
        Self {
            value: VarValue::Unset,
            attrs,
        }
    }

    pub fn is_set(&self) -> bool {
        !matches!(self.value, VarValue::Unset)
    }

    pub fn is_indexed(&self) -> bool {
        matches!(self.value, VarValue::Indexed(_))
    }

    pub fn is_assoc(&self) -> bool {
        matches!(self.value, VarValue::Assoc(_))
    }

    /// Reads the primary scalar view (`$var` or `${arr[0]}`).
    pub fn as_scalar_cow(&self) -> Option<Cow<'_, str>> {
        match &self.value {
            VarValue::Unset => None,
            VarValue::Scalar(s) => Some(Cow::Borrowed(s.as_str())),
            VarValue::IntFast(n) => Some(Cow::Owned(n.to_string())),
            VarValue::Indexed(m) => m.get(&0).map(|s| Cow::Borrowed(s.as_str())),
            VarValue::Assoc(m) => m.get("0").map(|s| Cow::Borrowed(s.as_str())),
        }
    }

    /// Reads integer value without heap allocation when stored in `IntFast`.
    pub fn as_i64(&self) -> Option<i64> {
        match &self.value {
            VarValue::IntFast(n) => Some(*n),
            VarValue::Scalar(s) => s.trim().parse::<i64>().ok(),
            VarValue::Indexed(m) => m.get(&0).and_then(|s| s.trim().parse::<i64>().ok()),
            VarValue::Assoc(m) => m.get("0").and_then(|s| s.trim().parse::<i64>().ok()),
            VarValue::Unset => None,
        }
    }

    /// Resolves an indexed array element supporting Bash negative subscripts (`-1` = last).
    pub fn get_indexed(&self, idx: i64) -> Option<Cow<'_, str>> {
        match &self.value {
            VarValue::Indexed(m) => {
                let real = resolve_indexed_key(m, idx)?;
                m.get(&real).map(|s| Cow::Borrowed(s.as_str()))
            }
            VarValue::Scalar(s) if idx == 0 || idx == -1 => Some(Cow::Borrowed(s.as_str())),
            VarValue::IntFast(n) if idx == 0 || idx == -1 => Some(Cow::Owned(n.to_string())),
            _ => None,
        }
    }

    /// Resolves an associative array element by string key.
    pub fn get_assoc(&self, key: &str) -> Option<&str> {
        match &self.value {
            VarValue::Assoc(m) => m.get(key).map(String::as_str),
            _ => None,
        }
    }

    /// Returns all element values in Bash order (`"${arr[@]}"`).
    pub fn all_elements(&self) -> Vec<String> {
        match &self.value {
            VarValue::Unset => Vec::new(),
            VarValue::Scalar(s) => vec![s.clone()],
            VarValue::IntFast(n) => vec![n.to_string()],
            VarValue::Indexed(m) => m.values().cloned().collect(),
            VarValue::Assoc(m) => m.values().cloned().collect(),
        }
    }

    /// Returns all keys (`"${!arr[@]}"`).
    pub fn all_keys(&self) -> Vec<String> {
        match &self.value {
            VarValue::Unset => Vec::new(),
            VarValue::Scalar(_) | VarValue::IntFast(_) => vec!["0".to_owned()],
            VarValue::Indexed(m) => m.keys().map(|k| k.to_string()).collect(),
            VarValue::Assoc(m) => m.keys().cloned().collect(),
        }
    }

    /// Number of elements (`${#arr[@]}`).
    pub fn elem_count(&self) -> usize {
        match &self.value {
            VarValue::Unset => 0,
            VarValue::Scalar(_) | VarValue::IntFast(_) => 1,
            VarValue::Indexed(m) => m.len(),
            VarValue::Assoc(m) => m.len(),
        }
    }

    /// Appends scalar string or integer addition depending on `INTEGER` attribute.
    pub fn append_scalar(&mut self, rhs: &str) {
        if self.attrs.is_integer() {
            let lhs = self.as_i64().unwrap_or(0);
            let add = rhs.trim().parse::<i64>().unwrap_or(0);
            self.value = VarValue::IntFast(lhs.wrapping_add(add));
            return;
        }
        let transformed = apply_case_transform(rhs.to_owned(), self.attrs);
        match &mut self.value {
            VarValue::Scalar(s) => s.push_str(&transformed),
            VarValue::IntFast(n) => {
                let mut s = n.to_string();
                s.push_str(&transformed);
                self.value = VarValue::Scalar(s);
            }
            VarValue::Unset => self.value = VarValue::Scalar(transformed),
            VarValue::Indexed(m) => {
                m.entry(0).or_default().push_str(&transformed);
            }
            VarValue::Assoc(m) => {
                m.entry("0".to_owned()).or_default().push_str(&transformed);
            }
        }
    }
}

/// Resolves a signed Bash array index against a sparse `BTreeMap<usize, String>`.
pub fn resolve_indexed_key(map: &BTreeMap<usize, String>, idx: i64) -> Option<usize> {
    if idx >= 0 {
        return Some(idx as usize);
    }
    let max_key = *map.keys().next_back()? as i64;
    let target = max_key + 1 + idx;
    (target >= 0).then_some(target as usize)
}

/// Applies `-l` (lowercase) or `-u` (uppercase) declaration attributes.
pub fn apply_case_transform(val: String, attrs: VarAttrs) -> String {
    if attrs.has(VarAttrs::LOWERCASE) {
        val.to_lowercase()
    } else if attrs.has(VarAttrs::UPPERCASE) {
        val.to_uppercase()
    } else {
        val
    }
}

/// Deduplicates vector preserving first-occurrence order (for Zsh `typeset -U`).
pub fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}
