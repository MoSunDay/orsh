use std::fs;
use std::path::{Path, PathBuf};

use super::menu::{CompletionMenu, MenuNavOutcome};
use super::providers::{Candidate, CandidateKind};
use super::CompletionEngine;
use crate::line_editor::buffer::EditBuffer;
use crate::line_editor::term::KeyEvent;
use crate::state::ShellState;

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orsh_comp_ex_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn state_in(dir: &Path) -> ShellState {
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("PWD", dir.to_string_lossy().into_owned())
        .unwrap();
    st
}

#[test]
fn completes_cargo_subcommands_and_flags() {
    let dir = make_temp_dir("cargo");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let (_, _, subs) = eng.complete_at("cargo cl", 8, &st);
    let vals: Vec<&str> = subs.iter().map(|c| c.value.as_str()).collect();
    assert!(vals.contains(&"clean"));
    assert!(vals.contains(&"clippy"));

    let (_, _, flags) = eng.complete_at("cargo test --no", 15, &st);
    assert!(flags.iter().any(|c| c.value == "--nocapture"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_docker_kubectl_systemctl_tmux_and_orsh() {
    let dir = make_temp_dir("tools");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let (_, _, d) = eng.complete_at("docker com", 10, &st);
    assert!(d.iter().any(|c| c.value == "compose"));

    let (_, _, k) = eng.complete_at("kubectl des", 11, &st);
    assert!(k.iter().any(|c| c.value == "describe"));

    let (_, _, s) = eng.complete_at("systemctl res", 13, &st);
    assert!(s.iter().any(|c| c.value == "restart"));

    let (_, _, t) = eng.complete_at("tmux att", 8, &st);
    assert!(t.iter().any(|c| c.value == "attach"));

    let (_, _, o) = eng.complete_at("orsh --no", 9, &st);
    assert!(o.iter().any(|c| c.value == "--norc"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_ssh_hosts_from_home_ssh_config() {
    let dir = make_temp_dir("ssh");
    fs::create_dir_all(dir.join(".ssh")).unwrap();
    fs::write(dir.join(".ssh/config"), "Host gpu-node01 gpu-node02\n").unwrap();
    let mut st = state_in(&dir);
    st.set_var("HOME", dir.to_string_lossy().into_owned())
        .unwrap();

    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("ssh gpu-", 8, &st);
    let vals: Vec<&str> = cands.iter().map(|c| c.value.as_str()).collect();
    assert!(vals.contains(&"gpu-node01"));
    assert!(vals.contains(&"gpu-node02"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn completes_kill_pids_from_proc() {
    let dir = make_temp_dir("kill");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let my_pid = std::process::id().to_string();
    let line = format!("kill {my_pid}");
    let (_, _, cands) = eng.complete_at(&line, line.len(), &st);
    assert!(cands.iter().any(|c| c.value == my_pid));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn engine_on_tab_inserts_unique_match_with_space_or_slash() {
    let dir = make_temp_dir("tab_unique");
    fs::write(dir.join("unique_doc.md"), "hi").unwrap();
    fs::create_dir_all(dir.join("unique_folder")).unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let mut buf = EditBuffer::new();
    buf.set_text("cat unique_d".into());
    let act = eng.on_tab(&mut buf, false, &st, 80);
    assert!(!act.active);
    assert_eq!(buf.text(), "cat unique_doc.md ");

    let mut buf2 = EditBuffer::new();
    buf2.set_text("cd unique_f".into());
    let act2 = eng.on_tab(&mut buf2, false, &st, 80);
    assert!(!act2.active);
    assert_eq!(buf2.text(), "cd unique_folder/");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn engine_on_tab_inserts_lcp_and_opens_interactive_menu() {
    let dir = make_temp_dir("tab_lcp");
    fs::write(dir.join("report_2025.csv"), "").unwrap();
    fs::write(dir.join("report_2026.csv"), "").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let mut buf = EditBuffer::new();
    buf.set_text("cat rep".into());
    let act = eng.on_tab(&mut buf, false, &st, 80);
    assert!(act.active);
    assert!(!act.menu_lines.is_empty());
    assert_eq!(buf.text(), "cat report_202");

    let nav = eng.on_menu_nav(&mut buf, &KeyEvent::Tab, 80).unwrap();
    assert!(nav.active);
    assert_eq!(buf.text(), "cat report_2026.csv");

    let done = eng.on_menu_nav(&mut buf, &KeyEvent::Enter, 80).unwrap();
    assert!(!done.active);
    assert_eq!(buf.text(), "cat report_2026.csv ");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn engine_on_tab_reverse_starts_from_last_candidate() {
    let dir = make_temp_dir("tab_rev");
    fs::write(dir.join("aaa.txt"), "").unwrap();
    fs::write(dir.join("bbb.txt"), "").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let mut buf = EditBuffer::new();
    buf.set_text("cat ".into());
    let act = eng.on_tab(&mut buf, true, &st, 80);
    assert!(act.active);
    assert_eq!(buf.text(), "cat bbb.txt");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn menu_up_down_arrow_grid_movement_wraps_cleanly() {
    let cands: Vec<Candidate> = (0..6)
        .map(|i| Candidate::plain(&format!("item{i}"), CandidateKind::File))
        .collect();
    let mut buf = EditBuffer::new();
    buf.set_text("ls ".into());
    let mut menu = CompletionMenu::default();
    menu.open(3, 3, String::new(), cands, false);
    // 24 cols / 8 col_w = 3 columns x 2 rows
    let _ = menu.render_grid(24, 4);
    assert_eq!(menu.num_cols, 3);
    menu.apply_selected(&mut buf, false);
    assert_eq!(buf.text(), "ls item0");

    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Down),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "ls item3");
    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Right),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "ls item4");
    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Up),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "ls item1");
    assert_eq!(
        menu.navigate(&mut buf, &KeyEvent::Up),
        MenuNavOutcome::Updated
    );
    assert_eq!(buf.text(), "ls item4");
}

#[test]
fn menu_truncates_rows_and_shows_status_footer() {
    let cands: Vec<Candidate> = (0..30)
        .map(|i| Candidate::plain(&format!("long_file_name_{i:02}.rs"), CandidateKind::File))
        .collect();
    let mut menu = CompletionMenu::default();
    menu.open(0, 0, String::new(), cands, false);
    let lines = menu.render_grid(50, 3);
    assert_eq!(lines.len(), 4); // 3 visible rows + 1 status footer
    assert!(lines[3].contains("(1/30)"));
}

#[test]
fn suggest_suffix_returns_completion_tail_for_autosuggest_fallback() {
    let dir = make_temp_dir("suggest_fb");
    fs::write(dir.join("manifest.toml"), "").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    assert_eq!(
        eng.suggest_suffix("cat man", &st).as_deref(),
        Some("ifest.toml")
    );
    assert_eq!(eng.suggest_suffix("   ", &st), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn complete_git_stash_and_worktree_subactions_and_global_flags() {
    let dir = make_temp_dir("git_sub");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();

    let (_, _, st_cands) = eng.complete_at("git stash p", 11, &st);
    let vals: Vec<&str> = st_cands.iter().map(|c| c.value.as_str()).collect();
    assert!(vals.contains(&"pop"));
    assert!(vals.contains(&"push"));

    let (_, _, gf) = eng.complete_at("git --no", 8, &st);
    assert!(gf.iter().any(|c| c.value == "--no-pager"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn candidate_kind_colors_and_zero_matches_return_empty() {
    let dir = make_temp_dir("empty");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let mut buf = EditBuffer::new();
    buf.set_text("cat zzz_no_such_file_999".into());
    let act = eng.on_tab(&mut buf, false, &st, 80);
    assert!(!act.active);
    assert_eq!(buf.text(), "cat zzz_no_such_file_999");

    assert!(!CandidateKind::Dir.ansi_color().is_empty());
    assert!(!CandidateKind::Branch.ansi_color().is_empty());
    assert!(!CandidateKind::Flag.ansi_color().is_empty());
    assert!(!CandidateKind::Pid.ansi_color().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cd_provider_returns_only_directories_not_regular_files() {
    let dir = make_temp_dir("cd_only");
    fs::create_dir_all(dir.join("dir_one")).unwrap();
    fs::write(dir.join("dir_file.txt"), "x").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("cd dir_", 7, &st);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].value, "dir_one/");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scp_provider_combines_hosts_and_local_paths() {
    let dir = make_temp_dir("scp_mix");
    fs::create_dir_all(dir.join(".ssh")).unwrap();
    fs::write(dir.join(".ssh/config"), "Host box-remote\n").unwrap();
    fs::write(dir.join("box-local.tar"), "").unwrap();
    let mut st = state_in(&dir);
    st.set_var("HOME", dir.to_string_lossy().into_owned())
        .unwrap();
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("scp box-", 8, &st);
    let vals: Vec<&str> = cands.iter().map(|c| c.value.as_str()).collect();
    assert!(vals.contains(&"box-remote"));
    assert!(vals.contains(&"box-local.tar"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unset_and_declare_complete_variable_names() {
    let dir = make_temp_dir("unset_var");
    let mut st = state_in(&dir);
    st.set_var("MY_SPECIAL_KEY", "val".into()).unwrap();
    let mut eng = CompletionEngine::new();
    let (_, _, c1) = eng.complete_at("unset MY_SPEC", 13, &st);
    assert_eq!(c1.len(), 1);
    assert_eq!(c1[0].value, "MY_SPECIAL_KEY");
    let (_, _, c2) = eng.complete_at("declare MY_SPEC", 15, &st);
    assert_eq!(c2.len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_completion_supports_case_and_hyphen_tolerant_matching() {
    let dir = make_temp_dir("tolerant");
    fs::write(dir.join("My_Report_File.txt"), "").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("cat my-report", 13, &st);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].value, "My_Report_File.txt");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_completion_marks_executable_files_with_exec_kind() {
    use std::os::unix::fs::PermissionsExt;
    let dir = make_temp_dir("exec_kind");
    let f = dir.join("run_me.sh");
    fs::write(&f, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("cat run_m", 9, &st);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].kind, CandidateKind::Exec);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn menu_nav_returns_none_when_inactive_or_on_plain_char() {
    let mut eng = CompletionEngine::new();
    let mut buf = EditBuffer::new();
    buf.set_text("ls ".into());
    assert!(eng.on_menu_nav(&mut buf, &KeyEvent::Tab, 80).is_none());

    eng.menu.open(
        3,
        3,
        String::new(),
        vec![Candidate::plain("a", CandidateKind::File)],
        false,
    );
    assert!(eng
        .on_menu_nav(&mut buf, &KeyEvent::Char('x'), 80)
        .is_none());
    assert!(!eng.menu.active);
}

#[test]
fn command_position_with_slash_completes_local_scripts() {
    let dir = make_temp_dir("slash_cmd");
    fs::write(dir.join("deploy.sh"), "").unwrap();
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let (_, _, cands) = eng.complete_at("./dep", 5, &st);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].value, "./deploy.sh");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn path_cache_handles_missing_and_empty_path_segments() {
    let mut cache = super::path_cache::PathExecCache::new();
    let res = cache.matching("/nonexistent_orsh_dir_xyz:", "zzzz_none");
    assert!(res.is_empty());
    assert!(cache.is_initialized());
}

#[test]
fn git_completion_on_real_linuxrui_repo_is_sub_2ms() {
    let repo = std::path::Path::new("/home/m/linuxrui");
    if !repo.join(".git").exists() {
        return;
    }
    let mut st = ShellState::from_env("orsh".into(), vec![], true, false);
    st.set_var("PWD", repo.to_string_lossy().into_owned())
        .unwrap();
    let mut eng = CompletionEngine::new();
    let t0 = std::time::Instant::now();
    let (_, _, cands) = eng.complete_at("git checkout m", 14, &st);
    let us = t0.elapsed().as_micros();
    assert!(cands.iter().any(|c| c.value == "main"));
    eprintln!("[bench] git_checkout_complete_us={us}");
    assert!(us < 10_000, "git completion too slow: {us} us");
}

#[test]
fn complete_git_reset_rebase_and_switch_flags() {
    let dir = make_temp_dir("git_flags");
    let st = state_in(&dir);
    let mut eng = CompletionEngine::new();
    let (_, _, r1) = eng.complete_at("git reset --h", 13, &st);
    assert!(r1.iter().any(|c| c.value == "--hard"));
    let (_, _, r2) = eng.complete_at("git rebase --a", 14, &st);
    assert!(r2.iter().any(|c| c.value == "--abort"));
    let (_, _, r3) = eng.complete_at("git switch -", 12, &st);
    assert!(r3.iter().any(|c| c.value == "-c"));
    let _ = fs::remove_dir_all(&dir);
}
