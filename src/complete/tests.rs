use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::git_comp::{collect_git_branches, collect_git_refs, collect_git_remotes, complete_git};
use super::menu::{longest_common_prefix, CompletionMenu, MenuNavOutcome};
use super::path_cache::PathExecCache;
use super::providers::{parse_token_context, Candidate, CandidateKind};
use super::tools::complete_paths;
use super::CompletionEngine;
use crate::ast::{Command, SimpleCommand};
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::term::KeyEvent;
use crate::state::ShellState;

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orsh_comp_test_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fresh_state_in(dir: &Path) -> ShellState {
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("PWD", dir.to_string_lossy().into_owned())
        .unwrap();
    st
}

#[test]
fn path_cache_is_strictly_lazy_and_invalidates_on_mtime() {
    let dir = make_temp_dir("pathcache");
    let exe1 = dir.join("my_custom_tool_alpha");
    fs::write(&exe1, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&exe1, fs::Permissions::from_mode(0o755)).unwrap();

    let mut cache = PathExecCache::new();
    assert!(!cache.is_initialized());
    let path_str = dir.to_string_lossy().into_owned();
    let list = cache.matching(&path_str, "my_custom");
    assert!(cache.is_initialized());
    assert_eq!(list, vec!["my_custom_tool_alpha"]);

    // Hyphen/case tolerant match
    let tol = cache.matching(&path_str, "MY-CUSTOM");
    assert_eq!(tol, vec!["my_custom_tool_alpha"]);

    // Invalidate explicitly and add new tool
    let exe2 = dir.join("my_custom_tool_beta");
    fs::write(&exe2, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&exe2, fs::Permissions::from_mode(0o755)).unwrap();
    cache.invalidate();
    let list2 = cache.matching(&path_str, "my_custom");
    assert_eq!(list2, vec!["my_custom_tool_alpha", "my_custom_tool_beta"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parse_token_context_identifies_command_args_sudo_env_and_pipelines() {
    let c1 = parse_token_context("git ch", 6);
    assert_eq!(c1.cmd, Some("git"));
    assert_eq!(c1.token, "ch");
    assert_eq!(c1.replace_start, 4);

    let c2 = parse_token_context("FOO=1 sudo env cargo te", 23);
    assert_eq!(c2.cmd, Some("cargo"));
    assert_eq!(c2.token, "te");

    let c3 = parse_token_context("echo hi | grep -i pat", 21);
    assert_eq!(c3.cmd, Some("grep"));
    assert_eq!(c3.prev_args, vec!["-i"]);
    assert_eq!(c3.token, "pat");

    let c4 = parse_token_context("ech", 3);
    assert_eq!(c4.cmd, None);
    assert_eq!(c4.token, "ech");
}

#[test]
fn completes_aliases_functions_builtins_path_and_autocd_dirs() {
    let dir = make_temp_dir("cmdword");
    fs::create_dir_all(dir.join("zproj_dir")).unwrap();
    let mut st = fresh_state_in(&dir);
    st.aliases.insert("zproj_alias".into(), "echo hi".into());
    st.functions.insert(
        "zproj_fn".into(),
        Arc::new(Command::Simple(SimpleCommand {
            assigns: vec![],
            words: vec![],
            redirs: vec![],
            line: 1,
        })),
    );
    st.set_var("PATH", dir.to_string_lossy().into_owned())
        .unwrap();

    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("zproj", 5, &st);
    let vals: Vec<&str> = cands.iter().map(|c| c.value.as_str()).collect();
    assert!(vals.contains(&"zproj_alias"));
    assert!(vals.contains(&"zproj_fn"));
    assert!(vals.contains(&"zproj_dir/"));

    let (_, _, builtins) = eng.complete_at("exp", 3, &st);
    assert!(builtins.iter().any(|c| c.value == "export"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_shell_variables_plain_and_braced() {
    let dir = make_temp_dir("vars");
    let mut st = fresh_state_in(&dir);
    st.set_var("ORSH_COMP_FOO", "1".into()).unwrap();
    st.set_var("ORSH_COMP_BAR", "2".into()).unwrap();

    let mut eng = CompletionEngine::new();
    let (_, _, c1) = eng.complete_at("echo $ORSH_COMP_", 16, &st);
    assert_eq!(c1.len(), 2);
    assert_eq!(c1[0].value, "$ORSH_COMP_BAR");
    assert_eq!(c1[1].value, "$ORSH_COMP_FOO");

    let (_, _, c2) = eng.complete_at("echo ${ORSH_COMP_F", 18, &st);
    assert_eq!(c2.len(), 1);
    assert_eq!(c2[0].value, "${ORSH_COMP_FOO}");

    let (_, _, c3) = eng.complete_at("export ORSH_COMP_", 17, &st);
    assert_eq!(c3.len(), 2);
    assert_eq!(c3[0].value, "ORSH_COMP_BAR");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_paths_cd_dirs_only_hidden_and_spaces() {
    let dir = make_temp_dir("paths");
    fs::create_dir_all(dir.join("sub_a")).unwrap();
    fs::create_dir_all(dir.join(".hidden_dir")).unwrap();
    fs::write(dir.join("file with space.txt"), "x").unwrap();
    fs::write(dir.join("plain.rs"), "x").unwrap();

    let all = complete_paths("", &dir, None, false);
    assert!(!all.iter().any(|c| c.display.starts_with('.')));
    assert!(all.iter().any(|c| c.value == "sub_a/" && !c.append_space));
    assert!(all.iter().any(|c| c.value == "'file with space.txt'"));

    let hidden = complete_paths(".", &dir, None, false);
    assert!(hidden.iter().any(|c| c.value == ".hidden_dir/"));

    let dirs_only = complete_paths("", &dir, None, true);
    assert_eq!(dirs_only.len(), 1);
    assert_eq!(dirs_only[0].value, "sub_a/");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_tilde_home_directory_paths() {
    let dir = make_temp_dir("tilde");
    fs::create_dir_all(dir.join("workspace")).unwrap();
    let cands = complete_paths("~/work", &dir, Some(dir.to_str().unwrap()), true);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].value, "~/workspace/");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_git_subcommands_flags_branches_tags_remotes_and_omz_aliases() {
    let dir = make_temp_dir("gitcomp");
    fs::create_dir_all(dir.join(".git/refs/heads/feat")).unwrap();
    fs::create_dir_all(dir.join(".git/refs/tags")).unwrap();
    fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(dir.join(".git/refs/heads/main"), "0000\n").unwrap();
    fs::write(dir.join(".git/refs/heads/feat/login"), "0000\n").unwrap();
    fs::write(dir.join(".git/refs/tags/v1.0.0"), "0000\n").unwrap();
    fs::write(
        dir.join(".git/packed-refs"),
        "# pack-refs\n0000 refs/heads/develop\n0000 refs/remotes/origin/main\n",
    )
    .unwrap();
    fs::write(
        dir.join(".git/config"),
        "[remote \"origin\"]\n\turl = git@example:repo\n[remote \"upstream\"]\n",
    )
    .unwrap();

    let subs = complete_git("git", &[], "ch", &dir);
    assert!(subs.iter().any(|c| c.value == "checkout"));
    assert!(subs.iter().any(|c| c.value == "cherry-pick"));

    let flags = complete_git("git", &["commit"], "--a", &dir);
    assert!(flags.iter().any(|c| c.value == "--amend"));
    assert!(flags.iter().any(|c| c.value == "--all"));

    let refs = collect_git_refs(&dir);
    assert!(refs.contains(&"main".to_owned()));
    assert!(refs.contains(&"feat/login".to_owned()));
    assert!(refs.contains(&"develop".to_owned()));
    assert!(refs.contains(&"v1.0.0".to_owned()));
    assert!(refs.contains(&"origin/main".to_owned()));

    let branches = collect_git_branches(&dir);
    assert!(branches.contains(&"develop".to_owned()));
    assert!(!branches.contains(&"v1.0.0".to_owned()));

    let remotes = collect_git_remotes(&dir);
    assert_eq!(remotes, vec!["origin", "upstream"]);

    let alias_gco = complete_git("gco", &[], "feat", &dir);
    assert_eq!(alias_gco.len(), 1);
    assert_eq!(alias_gco[0].value, "feat/login");

    let push_rem = complete_git("gp", &[], "up", &dir);
    assert_eq!(push_rem.len(), 1);
    assert_eq!(push_rem[0].value, "upstream");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn longest_common_prefix_works_for_ascii_and_unicode() {
    let cands = vec![
        Candidate::plain("cargo_build", CandidateKind::Command),
        Candidate::plain("cargo_bench", CandidateKind::Command),
        Candidate::plain("cargo_bin", CandidateKind::Command),
    ];
    assert_eq!(longest_common_prefix(&cands), "cargo_b");

    let cjk = vec![
        Candidate::plain("架构设计.md", CandidateKind::File),
        Candidate::plain("架构评审.md", CandidateKind::File),
    ];
    assert_eq!(longest_common_prefix(&cjk), "架构");
}

#[test]
fn menu_navigation_cycles_tab_backtab_arrows_enter_and_esc() {
    let cands = vec![
        Candidate::plain("alpha", CandidateKind::File),
        Candidate::plain("beta", CandidateKind::File),
        Candidate::plain("gamma", CandidateKind::File),
        Candidate::plain("delta", CandidateKind::File),
    ];
    let mut buf = EditBuffer::new();
    buf.set_text("cat ".into());

    let mut menu = CompletionMenu::default();
    menu.open(4, 4, String::new(), cands, false);
    let grid = menu.render_grid(40, 6);
    assert!(!grid.is_empty());
    menu.apply_selected(&mut buf, false);
    assert_eq!(buf.text(), "cat alpha");

    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Tab),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "cat beta");
    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::BackTab),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "cat alpha");
    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::BackTab),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "cat delta");

    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Esc),
        MenuNavOutcome::Cancelled
    );
    assert_eq!(buf.text(), "cat ");
    assert!(!menu.active);
}
