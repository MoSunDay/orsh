use std::path::Path;
use std::time::Instant;

use super::suggest::{
    parse_highlight_style, parse_strategies, partial_accept_word_len, suggest_from_history,
    suggest_match_prev_cmd, suggest_with_strategies, SuggestStrategy,
};
use super::zsh_fmt::{
    format_extended_record, metafy_zsh, parse_extended_header, parse_zsh_history, unmetafy_zsh,
};
use super::{History, HistoryNav};

fn temp_hist_path(tag: &str) -> std::path::PathBuf {
    let pid = std::process::id();
    std::env::temp_dir().join(format!("orsh_hist_test_{pid}_{tag}.zsh_history"))
}

#[test]
fn parses_extended_zsh_header_and_plain_lines() {
    let (ts, el, rest) = parse_extended_header(b": 1700000123:42;git status -sb").unwrap();
    assert_eq!(ts, 1700000123);
    assert_eq!(el, 42);
    assert_eq!(rest, b"git status -sb");

    assert!(parse_extended_header(b"plain command").is_none());
    assert!(parse_extended_header(b": bad:0;cmd").is_none());
}

#[test]
fn parses_mixed_extended_plain_and_multiline_records() {
    let raw = concat!(
        ": 1700000001:0;echo one\n",
        "plain two\n",
        ": 1700000002:3;for i in 1 2; do\\\n",
        "  echo $i\\\n",
        "done\n",
        ": 1700000003:0;ls -la\n",
    )
    .as_bytes();
    let recs = parse_zsh_history(raw);
    assert_eq!(recs.len(), 4);
    assert_eq!(recs[0].command, "echo one");
    assert_eq!(recs[1].timestamp, 0);
    assert_eq!(recs[1].command, "plain two");
    assert_eq!(recs[2].timestamp, 1700000002);
    assert_eq!(recs[2].elapsed, 3);
    assert_eq!(recs[2].command, "for i in 1 2; do\n  echo $i\ndone");
    assert_eq!(recs[3].command, "ls -la");
}

#[test]
fn metafy_and_unmetafy_roundtrip_cjk_and_special_bytes() {
    let samples = [
        "echo 你好世界",
        "git commit -m \"修复自动补全和中文主题\"",
        "plain ascii 123",
        "mixed 🚀 emoji & 中文",
    ];
    for s in samples {
        let meta = metafy_zsh(s.as_bytes());
        let decoded = unmetafy_zsh(&meta);
        assert_eq!(String::from_utf8(decoded).unwrap(), s);
    }
}

#[test]
fn handles_invalid_utf8_bytes_without_panic() {
    let raw = b": 1700000010:0;echo \xff\xfe bad\n: 1700000011:0;ok\n";
    let recs = parse_zsh_history(raw);
    assert_eq!(recs.len(), 2);
    assert!(recs[0].command.contains("echo "));
    assert_eq!(recs[1].command, "ok");
}

#[test]
fn roundtrips_extended_format_with_multiline_and_cjk_via_temp_file() {
    let path = temp_hist_path("roundtrip");
    let _ = std::fs::remove_file(&path);

    let mut h = History::with_path(path.clone());
    h.config.inc_append = false;
    assert!(h.push("echo 你好", 1700000001, 0));
    assert!(h.push("if true; then\n  echo 中文\nfi", 1700000002, 1));
    assert!(h.push("cargo test --release", 1700000003, 5));
    h.save_to_file(&path).unwrap();

    let mut h2 = History::new();
    let count = h2.load_from_file(&path).unwrap();
    let _ = std::fs::remove_file(&path);

    assert_eq!(count, 3);
    assert_eq!(h2.get(0), Some("echo 你好"));
    assert_eq!(h2.get(1), Some("if true; then\n  echo 中文\nfi"));
    assert_eq!(h2.get(2), Some("cargo test --release"));
    assert_eq!(h2.entry(2).unwrap().elapsed, 5);
}

#[test]
fn format_extended_record_escapes_newlines_with_backslash() {
    let encoded = format_extended_record("a\nb\nc", 12345, 7);
    let parsed = parse_zsh_history(&encoded);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].timestamp, 12345);
    assert_eq!(parsed[0].elapsed, 7);
    assert_eq!(parsed[0].command, "a\nb\nc");
}

#[test]
fn push_respects_ignore_dups_and_ignore_space_and_empty() {
    let mut h = History::new();
    h.config.inc_append = false;
    assert!(!h.push("", 1, 0));
    assert!(!h.push("   \t  ", 1, 0));
    assert!(!h.push(" secret_cmd", 1, 0));
    assert!(h.push("git status", 1, 0));
    assert!(!h.push("git status", 2, 0));
    assert!(h.push("git diff", 3, 0));
    assert!(h.push("git status", 4, 0));
    assert_eq!(h.len(), 3);
}

#[test]
fn incremental_append_writes_immediately_to_temp_file() {
    let path = temp_hist_path("inc_append");
    let _ = std::fs::remove_file(&path);

    let mut h = History::with_path(path.clone());
    h.push("echo first", 100, 0);
    h.push("echo second", 101, 2);

    let mut reloaded = History::new();
    let n = reloaded.load_from_file(&path).unwrap();
    let _ = std::fs::remove_file(&path);

    assert_eq!(n, 2);
    assert_eq!(reloaded.get(0), Some("echo first"));
    assert_eq!(reloaded.get(1), Some("echo second"));
}

#[test]
fn enforces_max_entries_limit() {
    let mut h = History::new();
    h.config.max_entries = 3;
    for i in 0..6 {
        h.push(&format!("cmd_{i}"), i as u64 + 1, 0);
    }
    assert_eq!(h.len(), 3);
    assert_eq!(h.get(0), Some("cmd_3"));
    assert_eq!(h.get(2), Some("cmd_5"));
}

#[test]
fn unique_recent_returns_deduplicated_newest_first() {
    let mut h = History::new();
    h.config.ignore_dups = false;
    for cmd in ["ls", "git status", "cargo test", "git status", "ls"] {
        h.push(cmd, 1, 0);
    }
    assert_eq!(h.unique_recent(), vec!["ls", "git status", "cargo test"]);
}

#[test]
fn history_nav_up_down_prefix_search_and_restore() {
    let mut h = History::new();
    h.push("git status", 1, 0);
    h.push("cargo test", 2, 0);
    h.push("git commit -m init", 3, 0);
    h.push("git diff --stat", 4, 0);

    let mut nav = HistoryNav::default();
    assert_eq!(nav.prev(&h, "git ").as_deref(), Some("git diff --stat"));
    assert_eq!(
        nav.prev(&h, "git diff --stat").as_deref(),
        Some("git commit -m init")
    );
    assert_eq!(
        nav.prev(&h, "git commit -m init").as_deref(),
        Some("git status")
    );
    assert_eq!(nav.prev(&h, "git status"), None);

    assert_eq!(nav.next(&h).as_deref(), Some("git commit -m init"));
    assert_eq!(nav.next(&h).as_deref(), Some("git diff --stat"));
    assert_eq!(nav.next(&h).as_deref(), Some("git "));
    assert_eq!(nav.next(&h), None);
}

#[test]
fn suggest_from_history_returns_newest_matching_suffix() {
    let mut h = History::new();
    h.push("cargo build", 1, 0);
    h.push("cargo test --workspace", 2, 0);
    h.push("git status -sb", 3, 0);

    assert_eq!(suggest_from_history(&h, "car"), Some("go test --workspace"));
    assert_eq!(suggest_from_history(&h, "cargo b"), Some("uild"));
    assert_eq!(suggest_from_history(&h, "cargo build"), None);
    assert_eq!(suggest_from_history(&h, ""), None);
    assert_eq!(suggest_from_history(&h, "   "), None);
    assert_eq!(suggest_from_history(&h, "nonexistent"), None);
}

#[test]
fn suggest_match_prev_cmd_prefers_contextual_followup() {
    let mut h = History::new();
    h.push("git add .", 1, 0);
    h.push("git commit -m feat", 2, 0);
    h.push("cargo check", 3, 0);
    h.push("git push origin main", 4, 0);

    assert_eq!(
        suggest_match_prev_cmd(&h, "git ", "git add ."),
        Some("commit -m feat")
    );
    assert_eq!(
        suggest_match_prev_cmd(&h, "git ", "cargo check"),
        Some("push origin main")
    );
}

#[test]
fn suggest_with_strategies_falls_back_to_completion() {
    let mut h = History::new();
    h.push("echo hello", 1, 0);
    let strategies = parse_strategies(Some("history completion"));

    let hit_hist = suggest_with_strategies(&h, "ec", None, &strategies, |_| Some("WRONG".into()));
    assert_eq!(hit_hist.as_deref(), Some("ho hello"));

    let hit_comp = suggest_with_strategies(&h, "sys", None, &strategies, |p| {
        if p == "sys" {
            Some("temctl status".into())
        } else {
            None
        }
    });
    assert_eq!(hit_comp.as_deref(), Some("temctl status"));
}

#[test]
fn parse_strategies_handles_defaults_and_unknowns() {
    assert_eq!(
        parse_strategies(None),
        vec![SuggestStrategy::History, SuggestStrategy::Completion]
    );
    assert_eq!(
        parse_strategies(Some("match_prev_cmd history")),
        vec![SuggestStrategy::MatchPrevCmd, SuggestStrategy::History]
    );
    assert_eq!(
        parse_strategies(Some("unknown")),
        vec![SuggestStrategy::History]
    );
}

#[test]
fn partial_accept_word_len_splits_words_cleanly() {
    let s = " --release --all-targets";
    let n1 = partial_accept_word_len(s);
    assert_eq!(&s[..n1], " --release");
    let rest = &s[n1..];
    let n2 = partial_accept_word_len(rest);
    assert_eq!(&rest[..n2], " --all-targets");

    let s2 = "status -sb";
    assert_eq!(&s2[..partial_accept_word_len(s2)], "status");
    assert_eq!(partial_accept_word_len(""), 0);
}

#[test]
fn parse_highlight_style_supports_palette_hex_and_attributes() {
    assert_eq!(parse_highlight_style("fg=8"), "\x1b[38;5;8m");
    assert_eq!(
        parse_highlight_style("fg=242,underline"),
        "\x1b[38;5;242;4m"
    );
    assert_eq!(
        parse_highlight_style("fg=#808080,bold,italic"),
        "\x1b[38;2;128;128;128;1;3m"
    );
    assert_eq!(parse_highlight_style("fg=cyan,bg=black"), "\x1b[36;40m");
    assert_eq!(parse_highlight_style(""), "\x1b[38;5;242m");
}

#[test]
fn load_missing_file_returns_zero_without_error() {
    let mut h = History::new();
    let missing = temp_hist_path("definitely_does_not_exist");
    let _ = std::fs::remove_file(&missing);
    assert_eq!(h.load_from_file(&missing).unwrap(), 0);
    assert!(h.is_empty());
}

#[test]
fn prefix_search_prev_and_next_direct_api() {
    let mut h = History::new();
    h.push("ls -a", 1, 0);
    h.push("pwd", 2, 0);
    h.push("ls -lh", 3, 0);

    let (i1, c1) = h.search_prefix_prev("ls", None).unwrap();
    assert_eq!((i1, c1), (2, "ls -lh"));
    let (i2, c2) = h.search_prefix_prev("ls", Some(i1)).unwrap();
    assert_eq!((i2, c2), (0, "ls -a"));
    assert!(h.search_prefix_prev("ls", Some(i2)).is_none());

    let (i3, c3) = h.search_prefix_next("ls", i2).unwrap();
    assert_eq!((i3, c3), (2, "ls -lh"));
}

#[test]
fn readonly_benchmark_on_real_zsh_history_and_sub_ms_suggest() {
    let real_path = Path::new("/home/m/.zsh_history");
    let raw = if real_path.exists() {
        std::fs::read(real_path).unwrap()
    } else {
        // Synthetic 3,100-entry extended history fallback for CI machines without ~/.zsh_history
        let mut buf = Vec::new();
        for i in 0..3100 {
            buf.extend_from_slice(
                format!(": {}:0;git commit -m \"msg {i}\"\n", 1700000000 + i).as_bytes(),
            );
        }
        buf
    };

    // Warm-up + measure pure parsing latency
    let mut h = History::new();
    h.load_from_bytes(&raw);
    assert!(
        h.len() >= 1000,
        "expected >=1000 history records, got {}",
        h.len()
    );

    let t0 = Instant::now();
    let mut h2 = History::new();
    h2.load_from_bytes(&raw);
    let load_us = t0.elapsed().as_micros();

    // Measure 1,000 autosuggest queries (both hit and miss)
    let queries = ["git ", "cargo ", "cd ", "ls ", "zzzz_unlikely_prefix_"];
    let t1 = Instant::now();
    let mut hits = 0usize;
    for _ in 0..200 {
        for q in queries {
            if h2.suggest(q).is_some() {
                hits += 1;
            }
        }
    }
    let avg_suggest_ns = t1.elapsed().as_nanos() / 1000;
    assert!(hits > 0 || !real_path.exists());

    // Log timing for evidence capture; in release mode load < 500 us and suggest < 50_000 ns
    eprintln!(
        "[bench] records={} arena_bytes={} load_us={} avg_suggest_ns={}",
        h2.len(),
        h2.arena_bytes(),
        load_us,
        avg_suggest_ns
    );
    // Generous debug-mode safety bound; release mode is verified separately in 04-2 gate
    assert!(
        avg_suggest_ns < 500_000,
        "suggest too slow: {avg_suggest_ns} ns"
    );
}
