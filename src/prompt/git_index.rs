//! Zero-fork pure-Rust `.git/index` (v2/v3/v4) binary parser, `libc::fstatat` worktree
//! comparison, and `(repo, mtime)` status cache.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::prompt::gitignore::{has_untracked_files, has_untracked_files_bytes};

/// Parsed metadata for a single tracked entry from `.git/index`.
#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub path: String,
    pub mtime_s: u32,
    pub ino: u32,
    pub mode: u32,
    pub size: u32,
    pub stage: u8,
    pub skip_worktree: bool,
    pub intent_to_add: bool,
}

/// Complete parsed `.git/index` snapshot (public owned representation for v4 & tests).
#[derive(Debug, Clone)]
pub struct ParsedGitIndex {
    pub version: u32,
    pub entries: Vec<IndexEntry>,
    pub root_tree_valid: bool,
    pub has_unmerged: bool,
    pub has_intent_to_add: bool,
}

#[derive(Clone, Copy)]
struct RawEntryMeta {
    mtime_s: u32,
    ino: u32,
    mode: u32,
    size: u32,
    flags: u16,
    stage: u8,
    skip_worktree: bool,
    intent_to_add: bool,
}

/// Parses the 62-byte (+ optional 2-byte v3+ extended) fixed header of a `.git/index` entry.
#[inline]
fn parse_entry_meta(data: &[u8], version: u32, pos: &mut usize) -> Option<RawEntryMeta> {
    if *pos + 62 > data.len() {
        return None;
    }
    let mtime_s = read_be_u32(data, *pos + 8);
    let ino = read_be_u32(data, *pos + 20);
    let mode = read_be_u32(data, *pos + 24);
    let size = read_be_u32(data, *pos + 36);
    let flags = u16::from_be_bytes([data[*pos + 60], data[*pos + 61]]);
    *pos += 62;
    let stage = ((flags >> 12) & 0x3) as u8;
    let mut skip_worktree = false;
    let mut intent_to_add = false;
    if version >= 3 && (flags & 0x4000) != 0 {
        if *pos + 2 > data.len() {
            return None;
        }
        let ext = u16::from_be_bytes([data[*pos], data[*pos + 1]]);
        *pos += 2;
        skip_worktree = (ext & 0x4000) != 0;
        intent_to_add = (ext & 0x2000) != 0;
    }
    Some(RawEntryMeta {
        mtime_s,
        ino,
        mode,
        size,
        flags,
        stage,
        skip_worktree,
        intent_to_add,
    })
}

/// Parses `.git/index` v2, v3 (extended flags), and v4 (prefix-compressed paths).
pub fn parse_git_index(data: &[u8]) -> Option<ParsedGitIndex> {
    if data.len() < 12 || &data[0..4] != b"DIRC" {
        return None;
    }
    let version = read_be_u32(data, 4);
    if !(2..=4).contains(&version) {
        return None;
    }
    let count = read_be_u32(data, 8) as usize;
    let mut entries = Vec::with_capacity(count.min(65_536));
    let mut pos = 12usize;
    let mut prev_path = String::new();
    let mut has_unmerged = false;
    let mut has_intent_to_add = false;

    for _ in 0..count {
        let entry_start = pos;
        let meta = parse_entry_meta(data, version, &mut pos)?;
        has_unmerged |= meta.stage != 0;
        has_intent_to_add |= meta.intent_to_add;

        let path = if version == 4 {
            let (strip_len, next_pos) = read_v4_varint(data, pos)?;
            pos = next_pos;
            let nul = data[pos..].iter().position(|&b| b == 0)?;
            let suffix = std::str::from_utf8(&data[pos..pos + nul]).ok()?;
            pos += nul + 1;
            let keep = prev_path.len().saturating_sub(strip_len);
            let mut full = String::with_capacity(keep + suffix.len());
            full.push_str(&prev_path[..keep]);
            full.push_str(suffix);
            prev_path = full.clone();
            full
        } else {
            let path_bytes = scan_v23_path(data, entry_start, &mut pos, meta.flags)?;
            String::from_utf8_lossy(path_bytes).into_owned()
        };

        entries.push(IndexEntry {
            path,
            mtime_s: meta.mtime_s,
            ino: meta.ino,
            mode: meta.mode,
            size: meta.size,
            stage: meta.stage,
            skip_worktree: meta.skip_worktree,
            intent_to_add: meta.intent_to_add,
        });
    }

    Some(ParsedGitIndex {
        version,
        entries,
        root_tree_valid: scan_tree_extension(data, pos),
        has_unmerged,
        has_intent_to_add,
    })
}

#[inline]
fn scan_v23_path<'a>(
    data: &'a [u8],
    entry_start: usize,
    pos: &mut usize,
    flags: u16,
) -> Option<&'a [u8]> {
    let name_len = (flags & 0x0FFF) as usize;
    let nul_pos = if name_len < 0x0FFF && *pos + name_len < data.len() && data[*pos + name_len] == 0
    {
        *pos + name_len
    } else {
        *pos + data[*pos..].iter().position(|&b| b == 0)?
    };
    let slice = &data[*pos..nul_pos];
    let raw_len = (nul_pos - entry_start) + 1;
    *pos = entry_start + ((raw_len + 7) & !7);
    Some(slice)
}

fn scan_tree_extension(data: &[u8], mut pos: usize) -> bool {
    let limit = data.len().saturating_sub(20);
    while pos + 8 <= limit {
        let sig = &data[pos..pos + 4];
        let ext_size = read_be_u32(data, pos + 4) as usize;
        pos += 8;
        if pos + ext_size > limit {
            break;
        }
        if sig == b"TREE" {
            return parse_tree_ext_root_valid(&data[pos..pos + ext_size]);
        }
        pos += ext_size;
    }
    false
}

#[inline]
fn read_be_u32(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn read_v4_varint(data: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut b = *data.get(pos)?;
    pos += 1;
    let mut val = (b & 0x7F) as usize;
    while (b & 0x80) != 0 {
        b = *data.get(pos)?;
        pos += 1;
        val = ((val + 1) << 7) | (b & 0x7F) as usize;
    }
    Some((val, pos))
}

fn parse_tree_ext_root_valid(body: &[u8]) -> bool {
    if body.first() != Some(&0) {
        return false;
    }
    let rest = &body[1..];
    let Some(sp) = rest.iter().position(|&b| b == b' ') else {
        return false;
    };
    std::str::from_utf8(&rest[..sp])
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .is_some_and(|n| n >= 0)
}

#[inline]
fn entry_modified_vs_stat(mode: u32, size: u32, mtime_s: u32, ino: u32, st: &libc::stat) -> bool {
    if (mode & 0o170000) == 0o160000 {
        return false;
    }
    let is_sym_idx = (mode & 0o170000) == 0o120000;
    let is_sym_fs = (st.st_mode & libc::S_IFMT) == libc::S_IFLNK;
    is_sym_idx != is_sym_fs
        || (st.st_size as u32) != size
        || (st.st_mtime as u32) != mtime_s
        || (ino != 0 && (st.st_ino as u32) != ino)
}

/// Zero-allocation fast path for v2/v3 `.git/index`: borrows in-buffer NUL-terminated paths
/// straight into `libc::fstatat(dirfd, ...)` and reuses sorted byte slices for untracked check.
fn compute_dirty_v23_fast(
    worktree: &Path,
    git_dir: &Path,
    data: &[u8],
    head_unborn: bool,
) -> Option<bool> {
    if data.len() < 12 || &data[0..4] != b"DIRC" {
        return None;
    }
    let version = read_be_u32(data, 4);
    if version != 2 && version != 3 {
        return None;
    }
    let count = read_be_u32(data, 8) as usize;
    let mut entries: Vec<(RawEntryMeta, &[u8])> = Vec::with_capacity(count.min(65_536));
    let mut pos = 12usize;

    for _ in 0..count {
        let entry_start = pos;
        let meta = parse_entry_meta(data, version, &mut pos)?;
        if meta.stage != 0 || meta.intent_to_add {
            return Some(true);
        }
        let path_bytes = scan_v23_path(data, entry_start, &mut pos, meta.flags)?;
        entries.push((meta, path_bytes));
    }

    let dirfd = open_dir_fd(worktree)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let mut worktree_dirty = false;
    for &(m, path_bytes) in &entries {
        if m.skip_worktree {
            continue;
        }
        let rc = unsafe {
            libc::fstatat(
                dirfd,
                path_bytes.as_ptr() as *const libc::c_char,
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 || entry_modified_vs_stat(m.mode, m.size, m.mtime_s, m.ino, &st) {
            worktree_dirty = true;
            break;
        }
    }
    unsafe {
        libc::close(dirfd);
    }
    if worktree_dirty {
        return Some(true);
    }

    let tracked: Vec<&[u8]> = entries.iter().map(|&(_, p)| p).collect();
    if has_untracked_files_bytes(worktree, git_dir, &tracked) {
        return Some(true);
    }
    if scan_tree_extension(data, pos) {
        return Some(false);
    }
    Some(
        (head_unborn && !entries.is_empty())
            || (!head_unborn && run_git_diff_index_cached(worktree)),
    )
}

fn open_dir_fd(path: &Path) -> Option<libc::c_int> {
    let c_root = CString::new(path.as_os_str().as_bytes()).ok()?;
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
    let fd = unsafe { libc::open(c_root.as_ptr(), flags) };
    (fd >= 0).then_some(fd)
}

fn run_git_diff_index_cached(worktree: &Path) -> bool {
    Command::new("git")
        .args(["diff-index", "--quiet", "--cached", "HEAD"])
        .current_dir(worktree)
        .status()
        .is_ok_and(|s| !s.success())
}

/// Owned `ParsedGitIndex` worktree modification check (v4 fallback).
pub fn has_worktree_modifications(worktree: &Path, index: &ParsedGitIndex) -> bool {
    if index.has_unmerged || index.has_intent_to_add {
        return true;
    }
    let Some(dirfd) = open_dir_fd(worktree) else {
        return false;
    };
    let mut cbuf = Vec::with_capacity(256);
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let dirty = index.entries.iter().any(|e| {
        if e.skip_worktree || e.stage != 0 {
            return false;
        }
        cbuf.clear();
        cbuf.extend_from_slice(e.path.as_bytes());
        cbuf.push(0);
        let rc = unsafe {
            libc::fstatat(
                dirfd,
                cbuf.as_ptr() as *const libc::c_char,
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        rc != 0 || entry_modified_vs_stat(e.mode, e.size, e.mtime_s, e.ino, &st)
    });
    unsafe { libc::close(dirfd) };
    dirty
}

/// Cached repository dirty-state record keyed by `(worktree, head_mtime, index_mtime, root_mtime)`.
#[derive(Debug, Clone, Default)]
pub struct GitStatusCache {
    last_key: Option<(PathBuf, i64, i64, i64)>,
    last_dirty: bool,
}

impl GitStatusCache {
    pub fn check_dirty(&mut self, worktree: &Path, git_dir: &Path, head_unborn: bool) -> bool {
        let head_m = mtime_nanos(&git_dir.join("HEAD"));
        let idx_path = git_dir.join("index");
        let idx_m = mtime_nanos(&idx_path);
        let root_m = mtime_nanos(worktree);
        let key = (worktree.to_path_buf(), head_m, idx_m, root_m);
        if self.last_key.as_ref() == Some(&key) {
            return self.last_dirty;
        }
        let dirty = compute_dirty(worktree, git_dir, &idx_path, head_unborn);
        self.last_key = Some(key);
        self.last_dirty = dirty;
        dirty
    }

    pub fn clear(&mut self) {
        self.last_key = None;
    }
}

fn mtime_nanos(path: &Path) -> i64 {
    fs::metadata(path)
        .map(|m| m.mtime() * 1_000_000_000 + m.mtime_nsec())
        .unwrap_or(0)
}

fn compute_dirty(worktree: &Path, git_dir: &Path, idx_path: &Path, head_unborn: bool) -> bool {
    let Ok(bytes) = fs::read(idx_path) else {
        return has_untracked_files_bytes(worktree, git_dir, &[]);
    };
    if let Some(dirty) = compute_dirty_v23_fast(worktree, git_dir, &bytes, head_unborn) {
        return dirty;
    }
    let Some(index) = parse_git_index(&bytes) else {
        return false;
    };
    if has_worktree_modifications(worktree, &index)
        || has_untracked_files(worktree, git_dir, &index)
    {
        return true;
    }
    !index.root_tree_valid
        && ((head_unborn && !index.entries.is_empty())
            || (!head_unborn && run_git_diff_index_cached(worktree)))
}
