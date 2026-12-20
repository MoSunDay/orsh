use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::trigger::{
    collect_env_vars, collect_proc_pids, detect_trigger, parse_etc_hosts, parse_ssh_config_hosts,
    TriggerKind,
};
use super::widgets::{build_history_fzf_payload, collect_fs_candidates, fallback_history_search};
use super::{
    build_fzf_args, find_fzf_binary, resolve_fzf_command, run_fzf_stdin, shell_quote,
    split_shell_opts, FzfResult,
};
use crate::history::History;
use crate::line_editor::buffer::EditBuffer;
use crate::state::ShellState;

fn fresh_state() -> ShellState {
    ShellState::from_env("orsh".into(), vec![], true, false)
}

#[test]
fn split_shell_opts_handles_quotes_and_escapes() {
    let opts = split_shell_opts("--height 40% --bind 'ctrl-y:execute(echo hi)' --prompt=\"fzf> \"");
    assert_eq!(
        opts,
        vec![
            "--height",
            "40%",
            "--bind",
            "ctrl-y:execute(echo hi)",
            "--prompt=fzf> "
        ]
    );
}

#[test]
fn split_shell_opts_handles_backslash_and_empty() {
    assert!(split_shell_opts("   \t ").is_empty());
    assert_eq!(
        split_shell_opts(r#"--foo\ bar baz"#),
        vec!["--foo bar", "baz"]
    );
}

#[test]
fn build_fzf_args_merges_default_widget_and_extra_opts() {
    let mut st = fresh_state();
    st.set_var("FZF_DEFAULT_OPTS", "--border --color=dark".into())
        .unwrap();
    st.set_var("FZF_CTRL_R_OPTS", "--exact".into()).unwrap();
    let args = build_fzf_args(&st, Some("FZF_CTRL_R_OPTS"), &["+m".into()]);
    assert_eq!(args, vec!["--border", "--color=dark", "--exact", "+m"]);
}

#[test]
fn shell_quote_leaves_safe_paths_unquoted_and_escapes_specials() {
    assert_eq!(shell_quote("src/main.rs"), "src/main.rs");
    assert_eq!(shell_quote("my file.txt"), "'my file.txt'");
    assert_eq!(shell_quote("it's.sh"), "'it'\\''s.sh'");
    assert_eq!(shell_quote(""), "''");
    assert_eq!(shell_quote("a;rm -rf /"), "'a;rm -rf /'");
}

#[test]
fn discovers_local_fzf_preferring_home_fzf_bin() {
    let st = fresh_state();
    let found = find_fzf_binary(&st);
    if Path::new("/home/m/.fzf/bin/fzf").is_file() {
        assert_eq!(found.as_deref(), Some(Path::new("/home/m/.fzf/bin/fzf")));
    }
}

#[test]
fn missing_fzf_returns_unavailable_and_degrades_gracefully() {
    let mut st = fresh_state();
    st.set_var("ORSH_FZF_BIN", "/nonexistent/fzf_missing_bin".into())
        .unwrap();
    assert!(find_fzf_binary(&st).is_none());
    assert_eq!(
        run_fzf_stdin(&st, b"a\nb\n", None, &[], false),
        FzfResult::Unavailable
    );
}

#[test]
fn fallback_history_search_finds_matching_entry_when_fzf_absent() {
    let mut h = History::new();
    h.push("git status", 1, 0);
    h.push("cargo test --release", 2, 0);
    let mut buf = EditBuffer::new();
    buf.set_text("cargo".into());
    assert!(fallback_history_search(&mut buf, &h));
    assert_eq!(buf.text(), "cargo test --release");
}

#[test]
fn history_fzf_payload_deduplicates_newest_first_with_nul_delimiters() {
    let mut h = History::new();
    h.config.ignore_dups = false;
    h.push("ls", 1, 0);
    h.push("git status", 2, 0);
    h.push("ls", 3, 0);
    h.push("for i in 1 2; do\necho $i\ndone", 4, 0);

    let payload = build_history_fzf_payload(&h);
    let items: Vec<&str> = payload
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| std::str::from_utf8(s).unwrap())
        .collect();
    assert_eq!(
        items,
        vec!["for i in 1 2; do\necho $i\ndone", "ls", "git status"]
    );
}

#[test]
fn detect_trigger_recognizes_files_dirs_kill_ssh_and_env() {
    let m1 = detect_trigger("vim src/**", "**").unwrap();
    assert_eq!(m1.replace_start, 4);
    assert_eq!(
        m1.kind,
        TriggerKind::Files {
            base_dir: "src/".into(),
            prefix: String::new()
        }
    );

    let m2 = detect_trigger("cd ~/proj/rs**", "**").unwrap();
    assert_eq!(
        m2.kind,
        TriggerKind::Dirs {
            base_dir: "~/proj/".into(),
            prefix: "rs".into()
        }
    );

    let m3 = detect_trigger("kill -9 py**", "**").unwrap();
    assert_eq!(
        m3.kind,
        TriggerKind::KillPid {
            prefix: "py".into()
        }
    );

    let m4 = detect_trigger("ssh prod**", "**").unwrap();
    assert_eq!(
        m4.kind,
        TriggerKind::SshHost {
            prefix: "prod".into()
        }
    );

    let m5 = detect_trigger("export PA**", "**").unwrap();
    assert_eq!(
        m5.kind,
        TriggerKind::EnvVar {
            prefix: "PA".into()
        }
    );
}

#[test]
fn detect_trigger_handles_pipelines_custom_trigger_and_non_trigger() {
    let m = detect_trigger("echo ok && cd sub/**", "**").unwrap();
    assert_eq!(
        m.kind,
        TriggerKind::Dirs {
            base_dir: "sub/".into(),
            prefix: String::new()
        }
    );
    let m_custom = detect_trigger("ls ~~", "~~").unwrap();
    assert_eq!(m_custom.replace_start, 3);
    assert!(detect_trigger("ls src/", "**").is_none());
    assert!(detect_trigger("ls **", "").is_none());
}

#[test]
fn parse_ssh_config_and_etc_hosts_extract_clean_hosts() {
    let mut hosts = BTreeSet::new();
    parse_ssh_config_hosts(
        "# comment\nHost node01 node02 *\n  HostName 10.0.0.1\nHost !excluded web-box\n",
        &mut hosts,
    );
    parse_etc_hosts(
        "127.0.0.1 localhost myhost # inline\n::1 ip6-localhost\n",
        &mut hosts,
    );
    assert!(hosts.contains("node01"));
    assert!(hosts.contains("node02"));
    assert!(hosts.contains("web-box"));
    assert!(hosts.contains("localhost"));
    assert!(hosts.contains("myhost"));
    assert!(!hosts.contains("*"));
    assert!(!hosts.contains("!excluded"));
}

#[test]
fn collect_proc_pids_reads_current_process() {
    let pids = collect_proc_pids();
    let my_pid = std::process::id().to_string();
    assert!(!pids.is_empty());
    assert!(pids.iter().any(|l| l.trim_start().starts_with(&my_pid)));
}

#[test]
fn collect_env_vars_includes_state_variables() {
    let mut st = fresh_state();
    st.set_var("ORSH_FZF_TEST_VAR", "1".into()).unwrap();
    let vars = collect_env_vars(&st);
    assert!(vars.iter().any(|v| v == "ORSH_FZF_TEST_VAR"));
}

#[test]
fn collect_fs_candidates_respects_dirs_only_and_skips_git_target() {
    let root = std::env::temp_dir().join(format!("orsh_fzf_walk_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("alpha/nested")).unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("target/debug")).unwrap();
    fs::write(root.join("alpha/file.rs"), "fn main(){}").unwrap();
    fs::write(root.join("root.txt"), "hi").unwrap();

    let all = collect_fs_candidates(&root, false, 4, 100);
    let dirs = collect_fs_candidates(&root, true, 4, 100);
    let _ = fs::remove_dir_all(&root);

    assert!(all.contains(&"alpha".to_owned()));
    assert!(all.contains(&"alpha/file.rs".to_owned()));
    assert!(all.contains(&"root.txt".to_owned()));
    assert!(!all
        .iter()
        .any(|p| p.starts_with(".git") || p.starts_with("target")));

    assert!(dirs.contains(&"alpha".to_owned()));
    assert!(dirs.contains(&"alpha/nested".to_owned()));
    assert!(!dirs.contains(&"root.txt".to_owned()));
}

#[test]
fn resolve_fzf_command_respects_tmux_flags() {
    let mut st = fresh_state();
    if !Path::new("/home/m/.fzf/bin/fzf").is_file() {
        return;
    }
    st.set_var("TMUX", "".into()).unwrap();
    let (bin, args) = resolve_fzf_command(&st).unwrap();
    assert!(bin.ends_with("fzf"));
    assert!(args.is_empty());

    if Path::new("/home/m/.fzf/bin/fzf-tmux").is_file() {
        st.set_var("TMUX", "/tmp/tmux-1000/default,123,0".into())
            .unwrap();
        st.set_var("FZF_TMUX", "1".into()).unwrap();
        st.set_var("FZF_TMUX_HEIGHT", "50%".into()).unwrap();
        let (tbin, targs) = resolve_fzf_command(&st).unwrap();
        assert!(tbin.ends_with("fzf-tmux"));
        assert_eq!(targs, vec!["-d50%", "--"]);
    }
}

#[test]
fn live_fzf_filter_matches_multiline_nul_history_stream() {
    let st = fresh_state();
    if find_fzf_binary(&st).is_none() {
        return;
    }
    let mut h = History::new();
    h.push("git status -sb", 1, 0);
    h.push("cargo test --workspace", 2, 0);
    h.push("echo line1\necho line2", 3, 0);
    let payload = build_history_fzf_payload(&h);

    let res = run_fzf_stdin(
        &st,
        &payload,
        None,
        &["--read0".into(), "--print0".into(), "--filter=cargo".into()],
        true,
    );
    assert_eq!(
        res,
        FzfResult::Selected(vec!["cargo test --workspace".into()])
    );
}

#[test]
fn live_fzf_filter_returns_cancelled_on_zero_matches() {
    let st = fresh_state();
    if find_fzf_binary(&st).is_none() {
        return;
    }
    let res = run_fzf_stdin(
        &st,
        b"alpha\nbeta\ngamma\n",
        None,
        &["--filter=zzzz_no_match_999".into()],
        false,
    );
    assert_eq!(res, FzfResult::Cancelled);
}

#[test]
fn live_fzf_filter_selects_multiple_file_candidates() {
    let st = fresh_state();
    if find_fzf_binary(&st).is_none() {
        return;
    }
    let res = run_fzf_stdin(
        &st,
        b"src/main.rs\nsrc/lib.rs\nREADME.md\n",
        None,
        &["--filter=src/".into()],
        false,
    );
    match res {
        FzfResult::Selected(items) => {
            assert_eq!(items.len(), 2);
            assert!(items.contains(&"src/main.rs".to_owned()));
            assert!(items.contains(&"src/lib.rs".to_owned()));
        }
        other => panic!("expected Selected, got {other:?}"),
    }
}

#[test]
fn live_fzf_filter_handles_unicode_cjk_candidates() {
    let st = fresh_state();
    if find_fzf_binary(&st).is_none() {
        return;
    }
    let res = run_fzf_stdin(
        &st,
        "notes/架构设计.md\nnotes/readme.md\n".as_bytes(),
        None,
        &["--filter=架构".into()],
        false,
    );
    assert_eq!(res, FzfResult::Selected(vec!["notes/架构设计.md".into()]));
}

#[test]
fn live_fzf_filter_respects_fzf_default_opts() {
    let mut st = fresh_state();
    if find_fzf_binary(&st).is_none() {
        return;
    }
    st.set_var("FZF_DEFAULT_OPTS", "--exact".into()).unwrap();
    let res = run_fzf_stdin(
        &st,
        b"foobar\nfxoxoxbxaxr\n",
        None,
        &["--filter=foobar".into()],
        false,
    );
    assert_eq!(res, FzfResult::Selected(vec!["foobar".into()]));
}

#[test]
fn fuzzy_camelcase_and_scroll_window_behavior() {
    use crate::fzf::fuzzy::filter_and_rank;
    use crate::fzf::native_ui::{NativeFzfConfig, NativeFzfState};
    use crate::line_editor::term::KeyEvent;

    let cands = vec!["myfuzzyfinder".to_owned(), "myFuzzyFinder".to_owned()];
    let r = filter_and_rank(&cands, "mff", false);
    assert_eq!(cands[r[0].index], "myFuzzyFinder");

    let many: Vec<String> = (0..25).map(|i| format!("item_{i:02}")).collect();
    let cfg = NativeFzfConfig::default();
    let mut st = NativeFzfState::new(&many, &cfg);
    for _ in 0..8 {
        st.apply_key(KeyEvent::Ctrl('n'), &many, &cfg, 5);
    }
    assert_eq!(st.selected, 8);
    assert!(st.scroll >= 4 && st.selected < st.scroll + 5);
    st.apply_key(KeyEvent::Char('a'), &many, &cfg, 5);
    st.apply_key(KeyEvent::Home, &many, &cfg, 5);
    st.apply_key(KeyEvent::Delete, &many, &cfg, 5);
    assert!(st.query.is_empty());
}
