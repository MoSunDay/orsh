//! Fast `.gitignore` / `.git/info/exclude` matcher and zero-alloc `openat`/`readdir`
//! early-exit untracked file scanner.

use std::ffi::{CStr, CString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::expand::glob::glob_match;
use crate::prompt::git_index::ParsedGitIndex;

#[derive(Debug, Clone)]
enum RuleKind {
    Exact(Vec<u8>),
    Suffix(Vec<u8>),
    Glob(String),
}

#[derive(Debug, Clone)]
struct IgnoreRule {
    kind: RuleKind,
    dir_only: bool,
    anchored: bool,
    negated: bool,
    has_slash: bool,
}

fn load_ignore_rules(worktree: &Path, git_dir: &Path) -> Vec<IgnoreRule> {
    let mut rules = Vec::new();
    for path in [git_dir.join("info/exclude"), worktree.join(".gitignore")] {
        if let Ok(text) = fs::read_to_string(path) {
            parse_ignore_lines(&text, "", &mut rules);
        }
    }
    rules
}

fn parse_ignore_lines(text: &str, base_rel: &str, out: &mut Vec<IgnoreRule>) {
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (negated, mut pat) = match line.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let dir_only = pat.ends_with('/');
        if dir_only {
            pat = pat.trim_end_matches('/');
        }
        let anchored = pat.starts_with('/') || !base_rel.is_empty();
        if let Some(stripped) = pat.strip_prefix('/') {
            pat = stripped;
        }
        if pat.is_empty() {
            continue;
        }
        let full_pat = if base_rel.is_empty() {
            pat.to_owned()
        } else {
            format!("{base_rel}/{pat}")
        };
        let has_slash = full_pat.contains('/');
        let kind = classify_pattern(&full_pat);
        out.push(IgnoreRule {
            kind,
            dir_only,
            anchored,
            negated,
            has_slash,
        });
    }
}

fn classify_pattern(pat: &str) -> RuleKind {
    let has_meta = pat.bytes().any(|b| matches!(b, b'*' | b'?' | b'[' | b'\\'));
    if !has_meta {
        return RuleKind::Exact(pat.as_bytes().to_vec());
    }
    if let Some(rest) = pat.strip_prefix('*') {
        if !rest
            .bytes()
            .any(|b| matches!(b, b'*' | b'?' | b'[' | b'\\'))
        {
            return RuleKind::Suffix(rest.as_bytes().to_vec());
        }
    }
    RuleKind::Glob(pat.to_owned())
}

#[inline]
fn is_ignored_bytes(rel: &[u8], name: &[u8], is_dir: bool, rules: &[IgnoreRule]) -> bool {
    let mut ignored = false;
    for r in rules {
        if r.dir_only && !is_dir {
            continue;
        }
        let target = if r.anchored || r.has_slash { rel } else { name };
        let matched = match &r.kind {
            RuleKind::Exact(lit) => target == lit.as_slice(),
            RuleKind::Suffix(suf) => target.ends_with(suf.as_slice()),
            RuleKind::Glob(pat) => std::str::from_utf8(target)
                .map(|s| glob_match(pat, s, false, false))
                .unwrap_or(false),
        };
        if matched {
            ignored = !r.negated;
        }
    }
    ignored
}

/// Owned `ParsedGitIndex` convenience wrapper for untracked scanning.
pub fn has_untracked_files(worktree: &Path, git_dir: &Path, index: &ParsedGitIndex) -> bool {
    let mut tracked: Vec<&[u8]> = index.entries.iter().map(|e| e.path.as_bytes()).collect();
    tracked.sort_unstable();
    has_untracked_files_bytes(worktree, git_dir, &tracked)
}

/// Zero-alloc `openat`/`readdir` early-exit untracked file scanner against sorted byte paths.
pub fn has_untracked_files_bytes(worktree: &Path, git_dir: &Path, tracked: &[&[u8]]) -> bool {
    let mut rules = load_ignore_rules(worktree, git_dir);
    let Ok(c_root) = CString::new(worktree.as_os_str().as_bytes()) else {
        return false;
    };
    let root_fd = unsafe {
        libc::open(
            c_root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return false;
    }
    let mut rel_buf = Vec::with_capacity(256);
    let found = scan_dir_fd(root_fd, worktree, &mut rel_buf, tracked, &mut rules, 0);
    // `scan_dir_fd` takes ownership of `root_fd` via `fdopendir` -> `closedir`.
    found
}

fn scan_dir_fd(
    dirfd: libc::c_int,
    abs_dir: &Path,
    rel_buf: &mut Vec<u8>,
    tracked: &[&[u8]],
    rules: &mut Vec<IgnoreRule>,
    depth: usize,
) -> bool {
    if depth > 24 {
        unsafe {
            libc::close(dirfd);
        }
        return false;
    }
    let dirp = unsafe { libc::fdopendir(dirfd) };
    if dirp.is_null() {
        unsafe {
            libc::close(dirfd);
        }
        return false;
    }

    let saved_rules = rules.len();
    let saved_rel_len = rel_buf.len();

    // First collect entries in this directory (tiny Vec of raw names + d_type)
    // so if a subdir `.gitignore` exists we load it BEFORE checking sibling entries.
    let mut subdirs: Vec<Vec<u8>> = Vec::new();
    let mut files: Vec<Vec<u8>> = Vec::new();
    let mut has_sub_gitignore = false;

    loop {
        let ent = unsafe { libc::readdir(dirp) };
        if ent.is_null() {
            break;
        }
        let name_cstr = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let name = name_cstr.to_bytes();
        if name == b"." || name == b".." || name == b".git" {
            continue;
        }
        if !rel_buf.is_empty() && name == b".gitignore" {
            has_sub_gitignore = true;
        }
        let d_type = unsafe { (*ent).d_type };
        let is_dir = if d_type == libc::DT_DIR {
            true
        } else if d_type == libc::DT_UNKNOWN {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let rc = unsafe {
                libc::fstatat(
                    dirfd,
                    name_cstr.as_ptr(),
                    &mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            rc == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
        } else {
            false
        };
        if is_dir {
            subdirs.push(name.to_vec());
        } else {
            files.push(name.to_vec());
        }
    }

    if has_sub_gitignore {
        if let Ok(rel_str) = std::str::from_utf8(rel_buf) {
            if let Ok(text) = fs::read_to_string(abs_dir.join(".gitignore")) {
                parse_ignore_lines(&text, rel_str, rules);
            }
        }
    }

    let mut found = false;
    for name in &files {
        rel_buf.truncate(saved_rel_len);
        if saved_rel_len > 0 {
            rel_buf.push(b'/');
        }
        rel_buf.extend_from_slice(name);
        if is_ignored_bytes(rel_buf, name, false, rules) {
            continue;
        }
        if tracked.binary_search(&rel_buf.as_slice()).is_err() {
            found = true;
            break;
        }
    }

    if !found {
        for name in &subdirs {
            rel_buf.truncate(saved_rel_len);
            if saved_rel_len > 0 {
                rel_buf.push(b'/');
            }
            rel_buf.extend_from_slice(name);
            if is_ignored_bytes(rel_buf, name, true, rules) {
                continue;
            }
            // Fast skip: if this subdir is clean and has no tracked prefix AND isn't empty,
            // we still descend to catch untracked files inside new directories.
            if let Ok(c_name) = CString::new(name.as_slice()) {
                let sub_fd = unsafe {
                    libc::openat(
                        dirfd,
                        c_name.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                    )
                };
                if sub_fd >= 0 {
                    let sub_abs = abs_dir.join(std::ffi::OsStr::from_bytes(name));
                    if scan_dir_fd(sub_fd, &sub_abs, rel_buf, tracked, rules, depth + 1) {
                        found = true;
                        break;
                    }
                }
            }
        }
    }

    rel_buf.truncate(saved_rel_len);
    rules.truncate(saved_rules);
    unsafe {
        libc::closedir(dirp);
    }
    found
}
