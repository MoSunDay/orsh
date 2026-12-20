use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::git::{find_git_repo, inspect_vcs, read_git_head, read_omz_git_flags, VcsKind};
use super::git_index::{parse_git_index, GitStatusCache};
use super::themes::render_ys;
use super::PromptEngine;
use crate::jobs::JobTable;
use crate::state::ShellState;

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orsh_git_test_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git_run(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git command failed");
    assert!(st.success(), "git {args:?} failed");
}

fn git_porcelain_dirty(dir: &Path) -> bool {
    let out = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(dir)
        .output()
        .expect("git status failed");
    !out.stdout.is_empty()
}

fn build_synthetic_v4_index() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"DIRC");
    buf.extend_from_slice(&4u32.to_be_bytes());
    buf.extend_from_slice(&2u32.to_be_bytes());

    // Entry 1: "src/a.rs" (strip_len = 0)
    buf.extend_from_slice(&[0u8; 60]);
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.push(0); // varint strip_len = 0
    buf.extend_from_slice(b"src/a.rs\0");

    // Entry 2: "src/b.rs" (strip_len = 4 -> strips "a.rs", appends "b.rs")
    buf.extend_from_slice(&[0u8; 60]);
    buf.extend_from_slice(&0u16.to_be_bytes());
    buf.push(4); // varint strip_len = 4
    buf.extend_from_slice(b"b.rs\0");

    // Trailing 20-byte checksum
    buf.extend_from_slice(&[0u8; 20]);
    buf
}

fn build_synthetic_v3_index_with_intent() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"DIRC");
    buf.extend_from_slice(&3u32.to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes());

    let start = buf.len();
    buf.extend_from_slice(&[0u8; 60]);
    let flags: u16 = 0x4000 | 5; // extended flag + len 5
    buf.extend_from_slice(&flags.to_be_bytes());
    let ext_flags: u16 = 0x2000; // intent-to-add
    buf.extend_from_slice(&ext_flags.to_be_bytes());
    buf.extend_from_slice(b"x.txt\0");
    while (buf.len() - start) % 8 != 0 {
        buf.push(0);
    }
    buf.extend_from_slice(&[0u8; 20]);
    buf
}

#[test]
fn parses_synthetic_v4_prefix_compressed_index() {
    let raw = build_synthetic_v4_index();
    let idx = parse_git_index(&raw).unwrap();
    assert_eq!(idx.version, 4);
    assert_eq!(idx.entries.len(), 2);
    assert_eq!(idx.entries[0].path, "src/a.rs");
    assert_eq!(idx.entries[1].path, "src/b.rs");
}

#[test]
fn parses_synthetic_v3_extended_intent_to_add_flag() {
    let raw = build_synthetic_v3_index_with_intent();
    let idx = parse_git_index(&raw).unwrap();
    assert_eq!(idx.version, 3);
    assert_eq!(idx.entries.len(), 1);
    assert_eq!(idx.entries[0].path, "x.txt");
    assert!(idx.entries[0].intent_to_add);
    assert!(idx.has_intent_to_add);
}

#[test]
fn rejects_corrupt_git_index_header() {
    assert!(parse_git_index(b"NOPE").is_none());
    assert!(parse_git_index(b"DIRC\0\0\0\x09\0\0\0\0").is_none());
}

#[test]
fn git_lifecycle_clean_modified_deleted_untracked_ignored_and_staged_match_git_porcelain() {
    let dir = make_temp_dir("lifecycle");
    git_run(&dir, &["init", "-q", "-b", "main"]);
    git_run(&dir, &["config", "user.email", "test@orsh.local"]);
    git_run(&dir, &["config", "user.name", "orsh"]);

    fs::write(dir.join(".gitignore"), "*.log\nbuild/\n").unwrap();
    fs::write(dir.join("hello.txt"), "v1\n").unwrap();
    git_run(&dir, &["add", ".gitignore", "hello.txt"]);

    let mut cache = GitStatusCache::default();
    // Unborn branch with staged files => dirty
    let info_unborn = inspect_vcs(&dir, &mut cache, true).unwrap();
    assert_eq!(info_unborn.kind, VcsKind::Git);
    assert_eq!(info_unborn.branch, "main");
    assert_eq!(info_unborn.dirty, git_porcelain_dirty(&dir));
    assert!(info_unborn.dirty);

    // After commit => clean
    git_run(&dir, &["commit", "-q", "-m", "init"]);
    cache.clear();
    let info_clean = inspect_vcs(&dir, &mut cache, true).unwrap();
    assert!(!info_clean.dirty);
    assert_eq!(info_clean.dirty, git_porcelain_dirty(&dir));

    // Ignored file & ignored directory => still clean!
    fs::write(dir.join("debug.log"), "ignored\n").unwrap();
    fs::create_dir_all(dir.join("build")).unwrap();
    fs::write(dir.join("build/out.bin"), "ignored\n").unwrap();
    cache.clear();
    assert!(!inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(!git_porcelain_dirty(&dir));

    // Untracked file => dirty
    fs::write(dir.join("new.txt"), "untracked\n").unwrap();
    cache.clear();
    assert!(inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(git_porcelain_dirty(&dir));
    fs::remove_file(dir.join("new.txt")).unwrap();

    // Modified tracked file => dirty
    fs::write(dir.join("hello.txt"), "v2 modified longer\n").unwrap();
    cache.clear();
    assert!(inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(git_porcelain_dirty(&dir));

    // Staged modification (worktree matches index, differs from HEAD) => dirty
    git_run(&dir, &["add", "hello.txt"]);
    cache.clear();
    assert!(inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(git_porcelain_dirty(&dir));

    // Reset + checkout => clean again
    git_run(&dir, &["reset", "-q", "HEAD", "hello.txt"]);
    git_run(&dir, &["checkout", "--", "hello.txt"]);
    cache.clear();
    assert!(!inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(!git_porcelain_dirty(&dir));

    // Deleted tracked file => dirty
    fs::remove_file(dir.join("hello.txt")).unwrap();
    cache.clear();
    assert!(inspect_vcs(&dir, &mut cache, true).unwrap().dirty);
    assert!(git_porcelain_dirty(&dir));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detects_detached_head_subdirectory_and_hide_dirty_flag() {
    let dir = make_temp_dir("detached_hide");
    git_run(&dir, &["init", "-q", "-b", "dev"]);
    git_run(&dir, &["config", "user.email", "test@orsh.local"]);
    git_run(&dir, &["config", "user.name", "orsh"]);
    fs::create_dir_all(dir.join("sub/nested")).unwrap();
    fs::write(dir.join("sub/nested/f.txt"), "abc\n").unwrap();
    git_run(&dir, &["add", "."]);
    git_run(&dir, &["commit", "-q", "-m", "first"]);

    // Find repo from nested subdir
    let repo = find_git_repo(&dir.join("sub/nested")).unwrap();
    assert_eq!(repo.worktree, dir);

    // Detach HEAD
    git_run(&dir, &["checkout", "-q", "--detach", "HEAD"]);
    let (head_label, unborn) = read_git_head(&repo.git_dir, &repo.common_dir);
    assert_eq!(head_label.len(), 7);
    assert!(!unborn);

    // Enable oh-my-zsh.hide-dirty = 1
    git_run(&dir, &["config", "oh-my-zsh.hide-dirty", "1"]);
    let (hide_dirty, hide_status) = read_omz_git_flags(&repo.common_dir);
    assert!(hide_dirty);
    assert!(!hide_status);

    fs::write(dir.join("untracked.txt"), "dirty\n").unwrap();
    let mut cache = GitStatusCache::default();
    let info = inspect_vcs(&dir, &mut cache, true).unwrap();
    assert!(info.hide_dirty);
    assert!(!info.dirty);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detects_git_worktree_dot_git_pointer_file() {
    let dir = make_temp_dir("worktree_ptr");
    let main_repo = dir.join("main");
    let wt_dir = dir.join("wt");
    fs::create_dir_all(&main_repo).unwrap();
    git_run(&main_repo, &["init", "-q", "-b", "main"]);
    git_run(&main_repo, &["config", "user.email", "t@t"]);
    git_run(&main_repo, &["config", "user.name", "t"]);
    fs::write(main_repo.join("a.txt"), "hi\n").unwrap();
    git_run(&main_repo, &["add", "a.txt"]);
    git_run(&main_repo, &["commit", "-q", "-m", "init"]);
    git_run(
        &main_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature-wt",
            wt_dir.to_str().unwrap(),
        ],
    );

    let mut cache = GitStatusCache::default();
    let info = inspect_vcs(&wt_dir, &mut cache, true).unwrap();
    assert_eq!(info.branch, "feature-wt");
    assert!(!info.dirty);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detects_git_merge_action_and_hg_branch() {
    let dir = make_temp_dir("merge_hg");
    let hg = dir.join("hgrepo");
    fs::create_dir_all(hg.join(".hg")).unwrap();
    fs::write(hg.join(".hg/branch"), "stable\n").unwrap();
    let mut cache = GitStatusCache::default();
    let info = inspect_vcs(&hg, &mut cache, true).unwrap();
    assert_eq!(info.kind, VcsKind::Hg);
    assert_eq!(info.branch, "stable");

    let git_dir = dir.join("g/.git");
    fs::create_dir_all(&git_dir).unwrap();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(git_dir.join("MERGE_HEAD"), "0123456789abcdef\n").unwrap();
    let info2 = inspect_vcs(&dir.join("g"), &mut cache, false).unwrap();
    assert_eq!(info2.action.as_deref(), Some("MERGE"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_linuxrui_repo_parity_and_sub_ms_prompt_benchmark() {
    let repo = Path::new("/home/m/linuxrui");
    if !repo.join(".git/index").is_file() {
        return;
    }
    let expected_dirty = git_porcelain_dirty(repo);

    let mut state = ShellState::from_env("orsh".into(), vec![], true, false);
    state
        .set_var("PWD", repo.to_string_lossy().into_owned())
        .unwrap();
    state.set_var("ZSH_THEME", "ys".into()).unwrap();
    let jobs = JobTable::new();
    let mut engine = PromptEngine::new();

    // Cold render (no cache)
    let t0 = Instant::now();
    let ctx = engine.build_context(&state, &jobs, 1);
    let rendered = render_ys(&ctx);
    let cold_us = t0.elapsed().as_micros();

    let vcs = ctx.vcs.expect("expected git repo in /home/m/linuxrui");
    assert_eq!(vcs.kind, VcsKind::Git);
    assert_eq!(
        vcs.dirty, expected_dirty,
        "dirty mismatch vs git status --porcelain"
    );
    assert!(rendered.contains(&format!("git:\x1b[36m{}", vcs.branch)));

    // Warm render (cached mtimes)
    let t1 = Instant::now();
    let _p2 = engine.render(&state, &jobs, 2);
    let warm_us = t1.elapsed().as_micros();

    eprintln!(
        "[bench] linuxrui branch={} dirty={} cold_us={} warm_us={}",
        vcs.branch, vcs.dirty, cold_us, warm_us
    );
}
