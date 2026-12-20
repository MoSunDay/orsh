//! Zero-fork Git completion provider reading `.git/refs/`, `packed-refs`, and `.git/config`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::complete::providers::{filter_and_rank, Candidate, CandidateKind};
use crate::prompt::git::find_git_repo;

const GIT_SUBCOMMANDS: &[(&str, &str)] = &[
    ("add", "Add file contents to the index"),
    ("bisect", "Binary search commit history"),
    ("branch", "List, create, or delete branches"),
    ("checkout", "Switch branches or restore files"),
    ("cherry-pick", "Apply changes by existing commits"),
    ("clean", "Remove untracked files"),
    ("clone", "Clone a repository"),
    ("commit", "Record changes to the repository"),
    ("config", "Get and set repository options"),
    ("diff", "Show changes between commits/worktree"),
    ("fetch", "Download objects and refs from remote"),
    ("grep", "Print lines matching a pattern"),
    ("init", "Create an empty Git repository"),
    ("log", "Show commit logs"),
    ("merge", "Join development histories"),
    ("mv", "Move or rename a file"),
    ("pull", "Fetch and integrate with remote"),
    ("push", "Update remote refs"),
    ("rebase", "Reapply commits on top of another base"),
    ("reflog", "Manage reflog information"),
    ("remote", "Manage tracked repositories"),
    ("reset", "Reset current HEAD to specified state"),
    ("restore", "Restore working tree files"),
    ("revert", "Revert existing commits"),
    ("rm", "Remove files from working tree and index"),
    ("show", "Show various types of objects"),
    ("stash", "Stash changes in a dirty directory"),
    ("status", "Show the working tree status"),
    ("submodule", "Initialize, update or inspect submodules"),
    ("switch", "Switch branches"),
    ("tag", "Create, list, delete or verify tags"),
    ("worktree", "Manage multiple working trees"),
];

fn git_subcommand_flags(sub: &str) -> &'static [&'static str] {
    match sub {
        "add" => &[
            "-A", "--all", "-p", "--patch", "-u", "--update", "-f", "--force",
        ],
        "branch" => &[
            "-a", "--all", "-d", "-D", "-m", "-M", "-r", "-v", "--merged",
        ],
        "checkout" => &["-b", "-B", "-f", "--track", "--detach", "--orphan"],
        "commit" => &[
            "-m",
            "-a",
            "--all",
            "--amend",
            "--no-edit",
            "-s",
            "--signoff",
            "--no-verify",
        ],
        "diff" => &[
            "--staged",
            "--cached",
            "--stat",
            "--name-only",
            "--name-status",
            "-w",
        ],
        "fetch" => &["--all", "--prune", "-p", "--tags", "--depth"],
        "log" => &[
            "--oneline",
            "--graph",
            "--decorate",
            "--all",
            "--stat",
            "-n",
            "-p",
        ],
        "merge" => &["--no-ff", "--ff-only", "--squash", "--abort", "--continue"],
        "pull" => &[
            "--rebase",
            "--ff-only",
            "--no-rebase",
            "--autostash",
            "--tags",
        ],
        "push" => &[
            "-u",
            "--set-upstream",
            "-f",
            "--force",
            "--force-with-lease",
            "--tags",
            "--delete",
        ],
        "rebase" => &[
            "-i",
            "--interactive",
            "--continue",
            "--abort",
            "--skip",
            "--onto",
            "--autostash",
        ],
        "reset" => &["--soft", "--mixed", "--hard", "--keep", "HEAD~1"],
        "restore" => &["--staged", "--source", "--worktree"],
        "stash" => &[
            "push", "pop", "apply", "list", "show", "drop", "clear", "-u", "-m",
        ],
        "status" => &["-s", "--short", "-b", "--branch", "--porcelain", "-u"],
        "switch" => &["-c", "-C", "-d", "--detach", "-"],
        "tag" => &["-a", "-d", "-l", "-m", "-s", "--sort"],
        "worktree" => &["add", "list", "move", "prune", "remove"],
        _ => &["--help"],
    }
}

/// Completes arguments for `git` or OMZ git aliases (`gco`, `gsw`, `gm`, `grb`, `gp`, `gl`, `gd`).
pub fn complete_git(cmd: &str, args: &[&str], cur: &str, cwd: &Path) -> Vec<Candidate> {
    // Map OMZ aliases to their effective git subcommand.
    let (effective_sub, is_subcmd_pos) = match cmd {
        "git" | "g" => {
            if args.is_empty() {
                (None, true)
            } else {
                (Some(args[0]), false)
            }
        }
        "gco" | "gcb" => (Some("checkout"), false),
        "gsw" | "gswc" => (Some("switch"), false),
        "gb" | "gba" | "gbd" | "gbD" => (Some("branch"), false),
        "gm" | "gma" => (Some("merge"), false),
        "grb" | "grbi" => (Some("rebase"), false),
        "gp" | "gpf" | "gpsup" => (Some("push"), false),
        "gl" | "gup" => (Some("pull"), false),
        "gf" | "gfa" => (Some("fetch"), false),
        "gd" | "gds" => (Some("diff"), false),
        "glog" | "glol" => (Some("log"), false),
        "grh" | "grhh" => (Some("reset"), false),
        _ => (None, false),
    };

    if is_subcmd_pos {
        if cur.starts_with('-') {
            let flags = [
                "--version",
                "--help",
                "-C",
                "--git-dir",
                "--work-tree",
                "--no-pager",
            ];
            return filter_and_rank(flags.iter().map(|&f| Candidate::flag(f)), cur);
        }
        return filter_and_rank(
            GIT_SUBCOMMANDS
                .iter()
                .map(|&(name, desc)| Candidate::with_desc(name, CandidateKind::Command, desc)),
            cur,
        );
    }

    let Some(sub) = effective_sub else {
        return Vec::new();
    };

    if cur.starts_with('-') {
        return filter_and_rank(
            git_subcommand_flags(sub)
                .iter()
                .map(|&f| Candidate::flag(f)),
            cur,
        );
    }

    // Subcommand-specific sub-actions (stash, worktree) + refs/remotes
    let mut raw: Vec<Candidate> = Vec::new();
    if matches!(sub, "stash" | "worktree") && args.len() <= 1 {
        for &opt in git_subcommand_flags(sub) {
            if !opt.starts_with('-') {
                raw.push(Candidate::plain(opt, CandidateKind::Command));
            }
        }
    }

    if matches!(
        sub,
        "checkout"
            | "switch"
            | "branch"
            | "merge"
            | "rebase"
            | "diff"
            | "log"
            | "show"
            | "reset"
            | "cherry-pick"
            | "revert"
            | "tag"
    ) {
        let refs = collect_git_refs(cwd);
        for r in refs {
            raw.push(Candidate::plain(&r, CandidateKind::Branch));
        }
    }

    if matches!(sub, "push" | "pull" | "fetch" | "remote") {
        for rem in collect_git_remotes(cwd) {
            raw.push(Candidate::plain(&rem, CandidateKind::Host));
        }
        for br in collect_git_branches(cwd) {
            raw.push(Candidate::plain(&br, CandidateKind::Branch));
        }
    }

    filter_and_rank(raw.into_iter(), cur)
}

/// Zero-fork reader of local branches, remote branches, and tags from `.git/refs/` + `packed-refs`.
pub fn collect_git_refs(cwd: &Path) -> Vec<String> {
    let Some(repo) = find_git_repo(cwd) else {
        return Vec::new();
    };
    let mut refs = BTreeSet::new();
    walk_refs_dir(&repo.common_dir.join("refs/heads"), "", &mut refs);
    walk_refs_dir(&repo.common_dir.join("refs/remotes"), "", &mut refs);
    walk_refs_dir(&repo.common_dir.join("refs/tags"), "", &mut refs);
    parse_packed_refs(&repo.common_dir.join("packed-refs"), true, &mut refs);
    refs.into_iter().collect()
}

/// Zero-fork reader of local branches only.
pub fn collect_git_branches(cwd: &Path) -> Vec<String> {
    let Some(repo) = find_git_repo(cwd) else {
        return Vec::new();
    };
    let mut branches = BTreeSet::new();
    walk_refs_dir(&repo.common_dir.join("refs/heads"), "", &mut branches);
    parse_packed_refs(&repo.common_dir.join("packed-refs"), false, &mut branches);
    branches.into_iter().collect()
}

/// Zero-fork reader of configured remote names from `.git/config`.
pub fn collect_git_remotes(cwd: &Path) -> Vec<String> {
    let Some(repo) = find_git_repo(cwd) else {
        return Vec::new();
    };
    let Ok(cfg) = fs::read_to_string(repo.common_dir.join("config")) else {
        return Vec::new();
    };
    let mut remotes = BTreeSet::new();
    for raw in cfg.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("[remote \"") {
            if let Some(name) = rest.strip_suffix("\"]") {
                if !name.is_empty() {
                    remotes.insert(name.to_owned());
                }
            }
        }
    }
    remotes.into_iter().collect()
}

fn walk_refs_dir(dir: &Path, prefix: &str, out: &mut BTreeSet<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let fname = ent.file_name();
        let Some(name) = fname.to_str() else {
            continue;
        };
        if name == "HEAD" {
            continue;
        }
        let full = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        if ent.file_type().is_ok_and(|ft| ft.is_dir()) {
            walk_refs_dir(&ent.path(), &full, out);
        } else {
            out.insert(full);
        }
    }
}

fn parse_packed_refs(path: &Path, include_tags_and_remotes: bool, out: &mut BTreeSet<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        if line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let Some((_, ref_path)) = line.split_once(' ') else {
            continue;
        };
        let r = ref_path.trim();
        if let Some(b) = r.strip_prefix("refs/heads/") {
            out.insert(b.to_owned());
        } else if include_tags_and_remotes {
            if let Some(t) = r.strip_prefix("refs/tags/") {
                out.insert(t.to_owned());
            } else if let Some(rem) = r.strip_prefix("refs/remotes/") {
                if !rem.ends_with("/HEAD") {
                    out.insert(rem.to_owned());
                }
            }
        }
    }
}
