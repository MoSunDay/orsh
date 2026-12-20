//! Wave 2 TODO 09-2 tests: Pure-Rust zero-fork `fzf` extended-search scorer,
//! interactive `NativeFzfState` + ANSI frame renderer, `ORSH_FZF_MODE` dispatch,
//! and real POSIX PTY E2E test of built-in `Ctrl+R` TUI with `--norc`.

use std::ffi::CString;
use std::time::{Duration, Instant};

use orsh::fzf::fuzzy::{filter_and_rank, parse_query, score_candidate, TermKind};
use orsh::fzf::native_ui::{render_native_frame, NativeFzfConfig, NativeFzfState};
use orsh::fzf::{resolve_fzf_mode, FzfMode, FzfResult};
use orsh::line_editor::term::KeyEvent;
use orsh::state::ShellState;

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parse_query_extended_syntax_kinds_and_negation() {
    let terms = parse_query("'exact ^pre suf$ ^full$ !neg !^np !ns$ fuzzy");
    let got: Vec<(TermKind, bool)> = terms.iter().map(|t| (t.kind, t.negated)).collect();
    assert_eq!(
        got,
        vec![
            (TermKind::ExactSub, false),
            (TermKind::Prefix, false),
            (TermKind::Suffix, false),
            (TermKind::ExactFull, false),
            (TermKind::ExactSub, true),
            (TermKind::Prefix, true),
            (TermKind::Suffix, true),
            (TermKind::Fuzzy, false),
        ]
    );
}

#[test]
fn extended_exact_prefix_suffix_and_negated_matching() {
    let cands = svec(&[
        "git commit -m 'init'",
        "git commit --amend",
        "git push origin main",
        "cargo test --release",
        "echo git_commit_done",
    ]);

    // Multi-term AND + negation
    let r1 = filter_and_rank(&cands, "git 'commit !amend", true);
    let matched1: Vec<&str> = r1.iter().map(|m| cands[m.index].as_str()).collect();
    assert_eq!(
        matched1,
        vec!["git commit -m 'init'", "echo git_commit_done"]
    );

    // Prefix ^git
    let r2 = filter_and_rank(&cands, "^git !push", true);
    assert_eq!(r2.len(), 2);
    assert!(r2.iter().all(|m| cands[m.index].starts_with("git ")));

    // Suffix $
    let r3 = filter_and_rank(&cands, "release$", false);
    assert_eq!(r3.len(), 1);
    assert_eq!(cands[r3[0].index], "cargo test --release");

    // Full exact ^...$
    let r4 = filter_and_rank(&cands, "^cargo test --release$", false);
    assert_eq!(r4.len(), 1);
    assert_eq!(cands[r4[0].index], "cargo test --release");
}

#[test]
fn smart_case_matching_rules() {
    let cands = svec(&["Makefile", "makefile", "README.md", "readme.txt"]);
    // All-lowercase query -> case-insensitive
    let ci = filter_and_rank(&cands, "make", false);
    assert_eq!(ci.len(), 2);

    // Query with uppercase -> case-sensitive
    let cs = filter_and_rank(&cands, "Make", false);
    assert_eq!(cs.len(), 1);
    assert_eq!(cands[cs[0].index], "Makefile");

    let cs_readme = filter_and_rank(&cands, "^README", false);
    assert_eq!(cs_readme.len(), 1);
    assert_eq!(cands[cs_readme[0].index], "README.md");
}

#[test]
fn scoring_prefers_consecutive_and_word_boundary_matches() {
    let cands = svec(&[
        "s_x_r_x_c_fuzzy_random_stuff",
        "src/fzf/fuzzy.rs",
        "fuzzy.rs",
    ]);
    let ranked = filter_and_rank(&cands, "fuzzy.rs", false);
    assert_eq!(ranked.len(), 2);
    assert_eq!(cands[ranked[0].index], "fuzzy.rs");
    assert_eq!(cands[ranked[1].index], "src/fzf/fuzzy.rs");

    // Tightest span check: `rs` on `src/fzf/fuzzy.rs` matches `.rs` at indices 14,15
    let terms = parse_query("rs");
    let m = score_candidate("src/fzf/fuzzy.rs", &terms).unwrap();
    assert_eq!(m.positions, vec![14, 15]);
}

#[test]
fn unicode_candidates_and_match_positions() {
    let cands = svec(&["echo 你好世界", "git status", "ls 项目文档.md"]);
    let r = filter_and_rank(&cands, "你好", false);
    assert_eq!(r.len(), 1);
    assert_eq!(cands[r[0].index], "echo 你好世界");
    assert_eq!(r[0].positions, vec![5, 6]);
}

#[test]
fn history_tiebreak_preserves_recency_on_empty_or_tied_scores() {
    let cands = svec(&["git status", "cargo build", "ls -la"]);
    let r = filter_and_rank(&cands, "", true);
    let idx: Vec<usize> = r.iter().map(|m| m.index).collect();
    assert_eq!(idx, vec![0, 1, 2]);
}

#[test]
fn scores_3500_history_entries_fast() {
    let mut cands = Vec::with_capacity(3500);
    for i in 0..3500 {
        cands.push(format!("git commit -m 'feature update #{i}' --no-verify"));
    }
    cands[1234] = "cargo test --release --test fzf_native".to_owned();

    // Warm up once, then measure 5 runs and assert average is fast.
    let _ = filter_and_rank(&cands, "fzf native", true);
    let t0 = Instant::now();
    let runs = 10;
    let mut last_len = 0;
    for _ in 0..runs {
        let r = filter_and_rank(&cands, "fzf native", true);
        last_len = r.len();
    }
    let avg_us = t0.elapsed().as_micros() as f64 / runs as f64;
    assert_eq!(last_len, 1);
    // In release builds this is < 100 us; allow headroom for unoptimized debug test runs.
    let limit_us = if cfg!(debug_assertions) {
        8000.0
    } else {
        500.0
    };
    assert!(
        avg_us < limit_us,
        "expected < {limit_us} us for 3500 items, got {avg_us:.1} us"
    );
}

#[test]
fn native_ui_state_typing_editing_navigation_and_selection() {
    let cands = svec(&[
        "git status",
        "cargo clippy --all-targets",
        "cargo test --quiet",
        "ls -la",
    ]);
    let cfg = NativeFzfConfig {
        prompt: "HIST> ".to_owned(),
        initial_query: String::new(),
        multi: false,
        max_height: 8,
        preserve_order_tiebreak: true,
    };
    let mut st = NativeFzfState::new(&cands, &cfg);
    assert_eq!(st.matches.len(), 4);

    // Type "cargo"
    for ch in "cargo".chars() {
        assert!(st.apply_key(KeyEvent::Char(ch), &cands, &cfg, 8).is_none());
    }
    assert_eq!(st.matches.len(), 2);

    // Move down to second cargo match (`cargo test --quiet`)
    assert!(st.apply_key(KeyEvent::Down, &cands, &cfg, 8).is_none());
    assert_eq!(st.selected, 1);

    // Enter accepts the selected item
    let res = st.apply_key(KeyEvent::Enter, &cands, &cfg, 8);
    assert_eq!(
        res,
        Some(FzfResult::Selected(vec!["cargo test --quiet".to_owned()]))
    );
}

#[test]
fn native_ui_state_cancel_and_emacs_edits() {
    let cands = svec(&["alpha one", "beta two", "gamma three"]);
    let cfg = NativeFzfConfig::default();
    let mut st = NativeFzfState::new(&cands, &cfg);

    for ch in "alpha zzz".chars() {
        st.apply_key(KeyEvent::Char(ch), &cands, &cfg, 5);
    }
    assert_eq!(st.matches.len(), 0);

    // Ctrl+W deletes "zzz" -> "alpha " matches "alpha one"
    st.apply_key(KeyEvent::Ctrl('w'), &cands, &cfg, 5);
    assert_eq!(st.query, "alpha ");
    assert_eq!(st.matches.len(), 1);

    // Ctrl+U clears query -> all 3 match
    st.apply_key(KeyEvent::Ctrl('u'), &cands, &cfg, 5);
    assert_eq!(st.query, "");
    assert_eq!(st.matches.len(), 3);

    // Esc cancels cleanly
    assert_eq!(
        st.apply_key(KeyEvent::Esc, &cands, &cfg, 5),
        Some(FzfResult::Cancelled)
    );
}

#[test]
fn native_ui_multi_select_with_tab() {
    let cands = svec(&["src/main.rs", "src/lib.rs", "Cargo.toml"]);
    let cfg = NativeFzfConfig {
        multi: true,
        ..NativeFzfConfig::default()
    };
    let mut st = NativeFzfState::new(&cands, &cfg);

    // Mark row 0 (`src/main.rs`), cursor advances to row 1 (`src/lib.rs`)
    st.apply_key(KeyEvent::Tab, &cands, &cfg, 6);
    // Mark row 1 (`src/lib.rs`), cursor advances to row 2
    st.apply_key(KeyEvent::Tab, &cands, &cfg, 6);
    assert_eq!(st.marked.len(), 2);

    let res = st.apply_key(KeyEvent::Enter, &cands, &cfg, 6);
    assert_eq!(
        res,
        Some(FzfResult::Selected(vec![
            "src/main.rs".to_owned(),
            "src/lib.rs".to_owned()
        ]))
    );
}

#[test]
fn native_ui_render_frame_highlights_matches_and_sanitizes_newlines() {
    let cands = svec(&["echo line1\nline2", "cargo test"]);
    let cfg = NativeFzfConfig {
        prompt: "HIST> ".to_owned(),
        initial_query: "echo".to_owned(),
        ..NativeFzfConfig::default()
    };
    let st = NativeFzfState::new(&cands, &cfg);
    let frame = render_native_frame(&st, &cands, &cfg, 80, 6);
    assert!(frame.contains("HIST> "));
    assert!(frame.contains("1/2"));
    assert!(frame.contains("\x1b[1;32m"));
    assert!(
        frame.contains('↵'),
        "multiline candidates must render on 1 line"
    );
    assert!(
        frame.contains("\x1b[2A\r"),
        "cursor must return to query row"
    );
}

#[test]
fn resolve_fzf_mode_honors_env_and_external_only_opts() {
    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    for k in ["ORSH_FZF_MODE", "FZF_DEFAULT_OPTS", "FZF_CTRL_R_OPTS"] {
        let _ = state.scopes.unset_var(k);
    }
    let mode = |s: &ShellState| resolve_fzf_mode(s, Some("FZF_CTRL_R_OPTS"));

    assert_eq!(mode(&state), FzfMode::Native);
    let _ = state.set_var("ORSH_FZF_MODE", "external".to_owned());
    assert_eq!(mode(&state), FzfMode::External);

    let _ = state.set_var("ORSH_FZF_MODE", "native".to_owned());
    let _ = state.set_var("FZF_DEFAULT_OPTS", "--preview 'cat {}'".to_owned());
    assert_eq!(mode(&state), FzfMode::Native);

    let _ = state.set_var("ORSH_FZF_MODE", "auto".to_owned());
    let _ = state.set_var("ORSH_FZF_BIN", "/bin/true".to_owned());
    assert_eq!(mode(&state), FzfMode::External);

    let _ = state.set_var("ORSH_FZF_BIN", "/nonexistent/fzf".to_owned());
    assert_eq!(mode(&state), FzfMode::Native);
}

#[test]
fn pty_e2e_native_ctrl_r_picker_zero_fork_with_norc() {
    let bin = env!("CARGO_BIN_EXE_orsh");
    let tmp_hist = std::env::temp_dir().join(format!("orsh_nfzf_{}.txt", std::process::id()));
    std::fs::write(
        &tmp_hist,
        "echo alpha_entry\necho NATIVE_FZF_ZERO_FORK_2026\necho omega_entry\n",
    )
    .unwrap();

    let (mut master, mut slave) = (-1, -1);
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        },
        0
    );
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            libc::close(master);
            libc::setsid();
            libc::ioctl(slave, libc::TIOCSCTTY as _, 0);
            for fd in 0..3 {
                libc::dup2(slave, fd);
            }
            if slave > 2 {
                libc::close(slave);
            }
        }
        for (k, v) in [
            ("HISTFILE", tmp_hist.to_str().unwrap()),
            ("ORSH_FZF_MODE", "native"),
            ("PATH", "/usr/bin:/bin"),
            ("TERM", "xterm-256color"),
        ] {
            std::env::set_var(k, v);
        }
        let args = [bin, "--norc", "-i"].map(|s| CString::new(s).unwrap());
        let ptrs = [
            args[0].as_ptr(),
            args[1].as_ptr(),
            args[2].as_ptr(),
            std::ptr::null(),
        ];
        unsafe {
            libc::execv(args[0].as_ptr(), ptrs.as_ptr());
            libc::_exit(127);
        }
    }
    unsafe {
        libc::close(slave);
        let fl = libc::fcntl(master, libc::F_GETFL);
        libc::fcntl(master, libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
    let read_until = |needle: &str| {
        let (mut buf, deadline, mut chunk) = (
            String::new(),
            Instant::now() + Duration::from_secs(3),
            [0u8; 4096],
        );
        while Instant::now() < deadline {
            let n = unsafe { libc::read(master, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n > 0 {
                buf.push_str(&String::from_utf8_lossy(&chunk[..n as usize]));
                if buf.contains(needle) {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        buf
    };
    let send = |b: &[u8]| unsafe { libc::write(master, b.as_ptr().cast(), b.len()) };

    assert!(!read_until("$").is_empty());
    send(b"\x12");
    assert!(read_until("HIST>").contains("HIST>"));
    send(b"NFZF26");
    std::thread::sleep(Duration::from_millis(100));
    send(b"\r");
    std::thread::sleep(Duration::from_millis(100));
    send(b"\r");
    let out = read_until("NATIVE_FZF_ZERO_FORK_2026");
    send(b"exit\r");
    let mut status = 0;
    unsafe {
        libc::waitpid(pid, &mut status, 0);
        libc::close(master);
    }
    let _ = std::fs::remove_file(&tmp_hist);
    assert!(out.contains("NATIVE_FZF_ZERO_FORK_2026"), "output={out:?}");
}
