//! Lazy, `mtime`-invalidated `$PATH` executable index cache (zero startup cost).

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// Lazily populated cache of executable command names across `$PATH`.
///
/// Startup cost is strictly zero: directories are scanned only on the first
/// completion request, and re-scanned only when `$PATH` or any directory's `mtime` changes.
#[derive(Debug, Default, Clone)]
pub struct PathExecCache {
    cached_path: String,
    dir_mtimes: Vec<(String, i64)>,
    commands: Vec<String>,
    initialized: bool,
}

impl PathExecCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns whether the cache has been populated at least once.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Invalidates the cache so the next query refreshes from disk.
    pub fn invalidate(&mut self) {
        self.initialized = false;
        self.commands.clear();
        self.dir_mtimes.clear();
    }

    /// Ensures the cache is fresh for `path_var` and returns the sorted executable slice.
    pub fn executables(&mut self, path_var: &str) -> &[String] {
        if !self.is_fresh(path_var) {
            self.rebuild(path_var);
        }
        &self.commands
    }

    /// Returns all executable commands matching `prefix` (case-insensitive / hyphen-tolerant).
    pub fn matching(&mut self, path_var: &str, prefix: &str) -> Vec<String> {
        let all = self.executables(path_var);
        if prefix.is_empty() {
            return all.iter().take(200).cloned().collect();
        }
        let mut exact = Vec::new();
        let mut tolerant = Vec::new();

        // Fast binary search range for exact ASCII prefix matches.
        let start = all.partition_point(|s| s.as_str() < prefix);
        for cmd in &all[start..] {
            if cmd.starts_with(prefix) {
                exact.push(cmd.clone());
            } else {
                break;
            }
        }

        // Case-insensitive & `_`/`-` tolerant fallback if exact set is small.
        if exact.len() < 32 {
            let norm_p = normalize_tolerant(prefix);
            for cmd in all {
                if !cmd.starts_with(prefix) && normalize_tolerant(cmd).starts_with(&norm_p) {
                    tolerant.push(cmd.clone());
                    if tolerant.len() >= 64 {
                        break;
                    }
                }
            }
        }
        exact.extend(tolerant);
        exact
    }

    fn is_fresh(&self, path_var: &str) -> bool {
        if !self.initialized || self.cached_path != path_var {
            return false;
        }
        for (dir, saved_mt) in &self.dir_mtimes {
            let cur_mt = dir_mtime_nanos(Path::new(dir));
            if cur_mt != *saved_mt {
                return false;
            }
        }
        true
    }

    fn rebuild(&mut self, path_var: &str) {
        self.cached_path = path_var.to_owned();
        self.dir_mtimes.clear();
        let mut set = BTreeSet::new();

        for raw_dir in path_var.split(':') {
            let dir = if raw_dir.is_empty() { "." } else { raw_dir };
            let p = Path::new(dir);
            let mt = dir_mtime_nanos(p);
            self.dir_mtimes.push((dir.to_owned(), mt));

            let Ok(rd) = fs::read_dir(p) else {
                continue;
            };
            for ent in rd.flatten() {
                let fname = ent.file_name();
                let Some(name) = fname.to_str() else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                if let Ok(meta) = fs::metadata(ent.path()) {
                    if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
                        set.insert(name.to_owned());
                    }
                }
            }
        }

        self.commands = set.into_iter().collect();
        self.initialized = true;
    }
}

fn dir_mtime_nanos(dir: &Path) -> i64 {
    fs::metadata(dir)
        .map(|m| m.mtime() * 1_000_000_000 + m.mtime_nsec())
        .unwrap_or(0)
}

#[inline]
pub fn normalize_tolerant(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '_' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}
