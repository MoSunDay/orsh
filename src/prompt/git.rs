//! Zero-fork Git / Hg / SVN repository discovery and HEAD branch/state reader.

use std::fs;
use std::path::{Path, PathBuf};

use crate::prompt::git_index::GitStatusCache;

/// Supported VCS kinds matching OMZ `ys` theme (`hg`, `git`, `svn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsKind {
    Git,
    Hg,
    Svn,
}

/// Summary of repository state for prompt rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsInfo {
    pub kind: VcsKind,
    pub branch: String,
    pub dirty: bool,
    pub hide_dirty: bool,
    pub action: Option<String>,
}

/// Resolved `.git` directory locations (supports normal repos, worktrees, and submodules).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepoPaths {
    pub worktree: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

/// Walks upward from `cwd` looking for a `.git` directory or `gitdir:` pointer file.
pub fn find_git_repo(cwd: &Path) -> Option<GitRepoPaths> {
    let mut cur = cwd.to_path_buf();
    loop {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            return Some(GitRepoPaths {
                worktree: cur,
                git_dir: dot_git.clone(),
                common_dir: dot_git,
            });
        }
        if dot_git.is_file() {
            if let Ok(content) = fs::read_to_string(&dot_git) {
                if let Some(raw) = content.trim().strip_prefix("gitdir:") {
                    let target = raw.trim();
                    let git_dir = if Path::new(target).is_absolute() {
                        PathBuf::from(target)
                    } else {
                        cur.join(target)
                    };
                    let common_dir = resolve_common_dir(&git_dir);
                    return Some(GitRepoPaths {
                        worktree: cur,
                        git_dir,
                        common_dir,
                    });
                }
            }
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = fs::read_to_string(&commondir_file) {
        let rel = raw.trim();
        if !rel.is_empty() {
            let p = Path::new(rel);
            return if p.is_absolute() {
                p.to_path_buf()
            } else {
                git_dir.join(p)
            };
        }
    }
    git_dir.to_path_buf()
}

/// Parses `.git/HEAD`, returning `(display_branch_or_short_sha, is_unborn)`.
pub fn read_git_head(git_dir: &Path, common_dir: &Path) -> (String, bool) {
    let head_path = git_dir.join("HEAD");
    let Ok(raw) = fs::read_to_string(&head_path) else {
        return ("HEAD".to_owned(), true);
    };
    let trimmed = raw.trim();
    if let Some(ref_name) = trimmed.strip_prefix("ref:") {
        let full_ref = ref_name.trim();
        let branch = full_ref
            .strip_prefix("refs/heads/")
            .or_else(|| full_ref.strip_prefix("refs/tags/"))
            .unwrap_or(full_ref)
            .to_owned();
        let unborn = !ref_exists(git_dir, common_dir, full_ref);
        return (branch, unborn);
    }
    // Detached HEAD: raw commit SHA (try exact tag match in packed-refs, else 7-char short SHA)
    if trimmed.len() >= 7 {
        if let Some(tag) = find_tag_for_sha(common_dir, trimmed) {
            return (tag, false);
        }
        return (trimmed[..7].to_owned(), false);
    }
    ("HEAD".to_owned(), false)
}

fn ref_exists(git_dir: &Path, common_dir: &Path, full_ref: &str) -> bool {
    if git_dir.join(full_ref).is_file() || common_dir.join(full_ref).is_file() {
        return true;
    }
    if let Ok(packed) = fs::read_to_string(common_dir.join("packed-refs")) {
        for line in packed.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((_, r)) = line.split_once(' ') {
                if r.trim() == full_ref {
                    return true;
                }
            }
        }
    }
    false
}

fn find_tag_for_sha(common_dir: &Path, sha: &str) -> Option<String> {
    let packed = fs::read_to_string(common_dir.join("packed-refs")).ok()?;
    for line in packed.lines() {
        if line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        if let Some((h, r)) = line.split_once(' ') {
            if h == sha {
                if let Some(tag) = r.trim().strip_prefix("refs/tags/") {
                    return Some(tag.to_owned());
                }
            }
        }
    }
    None
}

/// Detects ongoing Git repository operations (rebase, merge, cherry-pick, bisect).
pub fn detect_git_action(git_dir: &Path) -> Option<String> {
    if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        return Some("REBASE".to_owned());
    }
    if git_dir.join("MERGE_HEAD").is_file() {
        return Some("MERGE".to_owned());
    }
    if git_dir.join("CHERRY_PICK_HEAD").is_file() {
        return Some("CHERRY-PICK".to_owned());
    }
    if git_dir.join("BISECT_LOG").is_file() {
        return Some("BISECT".to_owned());
    }
    None
}

/// Parses `[oh-my-zsh]` settings (`hide-dirty = 1`, `hide-status = 1`) from `.git/config`.
pub fn read_omz_git_flags(common_dir: &Path) -> (bool, bool) {
    let Ok(cfg) = fs::read_to_string(common_dir.join("config")) else {
        return (false, false);
    };
    let mut in_omz = false;
    let mut hide_dirty = false;
    let mut hide_status = false;
    for raw in cfg.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_omz = line.eq_ignore_ascii_case("[oh-my-zsh]");
            continue;
        }
        if !in_omz {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            let truthy = val == "1" || val.eq_ignore_ascii_case("true");
            if key.eq_ignore_ascii_case("hide-dirty") {
                hide_dirty = truthy;
            } else if key.eq_ignore_ascii_case("hide-status") {
                hide_status = truthy;
            }
        }
    }
    (hide_dirty, hide_status)
}

/// Inspects `cwd` for Git (primary), Hg, or SVN state without spawning subprocesses in normal paths.
pub fn inspect_vcs(cwd: &Path, cache: &mut GitStatusCache, check_dirty: bool) -> Option<VcsInfo> {
    if let Some(repo) = find_git_repo(cwd) {
        let (hide_dirty, hide_status) = read_omz_git_flags(&repo.common_dir);
        if hide_status {
            return None;
        }
        let (branch, unborn) = read_git_head(&repo.git_dir, &repo.common_dir);
        let action = detect_git_action(&repo.git_dir);
        let dirty = if check_dirty && !hide_dirty {
            cache.check_dirty(&repo.worktree, &repo.git_dir, unborn)
        } else {
            false
        };
        return Some(VcsInfo {
            kind: VcsKind::Git,
            branch,
            dirty,
            hide_dirty,
            action,
        });
    }

    // Lightweight Hg check (current dir `.hg`)
    let hg_dir = cwd.join(".hg");
    if hg_dir.is_dir() {
        let branch = fs::read_to_string(hg_dir.join("branch"))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "default".to_owned());
        return Some(VcsInfo {
            kind: VcsKind::Hg,
            branch,
            dirty: false,
            hide_dirty: false,
            action: None,
        });
    }

    // Lightweight SVN check
    if cwd.join(".svn").is_dir() {
        return Some(VcsInfo {
            kind: VcsKind::Svn,
            branch: "svn".to_owned(),
            dirty: false,
            hide_dirty: false,
            action: None,
        });
    }

    None
}
