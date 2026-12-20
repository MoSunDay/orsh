//! Additional unit tests for IFS splitting, glob matching, extglob, and pathname globbing.

use std::fs;
use std::path::PathBuf;

use crate::expand::glob::glob_match;
use crate::expand::pathname::expand_pathname;
use crate::expand::split::{decode_ansi_c, shell_quote};
use crate::expand::{expand_words, noop_cmd_subst, noop_proc_subst, ExpandCallbacks};
use crate::state::options::ShellOptions;
use crate::state::ShellState;

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orsh_expand_test_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn exp(s: &mut ShellState, words: &[&str]) -> Vec<String> {
    let mut cs = noop_cmd_subst;
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    let owned: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    expand_words(&owned, s, &mut cb).unwrap()
}

#[test]
fn ifs_default_whitespace_trimming_and_collapsing() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("V", "  one \t two\n\nthree  ".into()).unwrap();
    assert_eq!(exp(&mut s, &["$V"]), vec!["one", "two", "three"]);
}

#[test]
fn ifs_non_whitespace_preserves_empty_fields() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("IFS", ":".into()).unwrap();
    s.set_var("V", "a::b:".into()).unwrap();
    assert_eq!(exp(&mut s, &["$V"]), vec!["a", "", "b"]);
}

#[test]
fn ifs_empty_disables_splitting() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("IFS", "".into()).unwrap();
    s.set_var("V", "a b c".into()).unwrap();
    assert_eq!(exp(&mut s, &["$V"]), vec!["a b c"]);
}

#[test]
fn ifs_mixed_ws_and_non_ws_delimiters() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("IFS", " ,".into()).unwrap();
    s.set_var("V", "a , b , , c".into()).unwrap();
    assert_eq!(exp(&mut s, &["$V"]), vec!["a", "b", "", "c"]);
}

#[test]
fn quoted_text_is_never_ifs_split_or_globbed() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("V", "*.rs a b".into()).unwrap();
    assert_eq!(exp(&mut s, &["\"$V\""]), vec!["*.rs a b"]);
}

#[test]
fn embedded_quoted_at_attaches_prefix_and_suffix() {
    let mut s = ShellState::from_env("orsh".into(), vec!["x".into(), "y".into()], false, false);
    assert_eq!(exp(&mut s, &["\"pre-$@-post\""]), vec!["pre-x", "y-post"]);
}

#[test]
fn glob_match_wildcards_and_classes() {
    assert!(glob_match("*.rs", "main.rs", false, false));
    assert!(!glob_match("*.rs", "main.py", false, false));
    assert!(glob_match("a?c", "abc", false, false));
    assert!(glob_match("[a-c][0-9]", "b7", false, false));
    assert!(glob_match("[!0-9]*", "abc", false, false));
    assert!(!glob_match("[!0-9]*", "3bc", false, false));
}

#[test]
fn glob_match_posix_class_and_nocase() {
    assert!(glob_match("[[:digit:]][[:alpha:]]", "4z", false, false));
    assert!(glob_match("HELLO*", "hello_world", true, false));
    assert!(!glob_match("HELLO*", "hello_world", false, false));
}

#[test]
fn glob_match_extglob_all_five_operators() {
    assert!(glob_match("@(foo|bar).rs", "foo.rs", false, true));
    assert!(!glob_match("@(foo|bar).rs", "baz.rs", false, true));
    assert!(glob_match("!(*.o)", "main.rs", false, true));
    assert!(!glob_match("!(*.o)", "main.o", false, true));
    assert!(glob_match("a?(b|c)d", "ad", false, true));
    assert!(glob_match("a?(b|c)d", "acd", false, true));
    assert!(glob_match("+(ab|cd)", "abcdab", false, true));
    assert!(!glob_match("+(ab|cd)", "", false, true));
    assert!(glob_match("*(ab)", "", false, true));
}

#[test]
fn pathname_glob_matches_sorted_files_and_skips_dotfiles() {
    let dir = make_temp_dir("basic");
    fs::write(dir.join("b.txt"), "1").unwrap();
    fs::write(dir.join("a.txt"), "2").unwrap();
    fs::write(dir.join(".hidden.txt"), "3").unwrap();
    let pat = format!("{}/*.txt", dir.display());
    let opts = ShellOptions::default();
    let got = expand_pathname(&pat, &opts).unwrap();
    assert_eq!(
        got,
        vec![
            format!("{}/a.txt", dir.display()),
            format!("{}/b.txt", dir.display()),
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pathname_dotglob_and_nullglob_and_failglob() {
    let dir = make_temp_dir("opts");
    fs::write(dir.join(".secret"), "1").unwrap();
    let mut opts = ShellOptions {
        dotglob: true,
        ..ShellOptions::default()
    };
    let got = expand_pathname(&format!("{}/*", dir.display()), &opts).unwrap();
    assert_eq!(got, vec![format!("{}/.secret", dir.display())]);

    opts.nullglob = true;
    assert!(expand_pathname(&format!("{}/*.nope", dir.display()), &opts)
        .unwrap()
        .is_empty());

    opts.failglob = true;
    assert!(expand_pathname(&format!("{}/*.nope", dir.display()), &opts).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pathname_globstar_recursive_matching() {
    let dir = make_temp_dir("globstar");
    fs::create_dir_all(dir.join("sub/deep")).unwrap();
    fs::write(dir.join("top.rs"), "").unwrap();
    fs::write(dir.join("sub/mid.rs"), "").unwrap();
    fs::write(dir.join("sub/deep/leaf.rs"), "").unwrap();
    let opts = ShellOptions {
        globstar: true,
        ..ShellOptions::default()
    };
    let got = expand_pathname(&format!("{}/**/*.rs", dir.display()), &opts).unwrap();
    assert_eq!(got.len(), 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pathname_noglob_returns_literal() {
    let opts = ShellOptions {
        noglob: true,
        ..ShellOptions::default()
    };
    assert_eq!(expand_pathname("/tmp/*", &opts).unwrap(), vec!["/tmp/*"]);
}

#[test]
fn pathname_trailing_slash_filters_directories_only() {
    let dir = make_temp_dir("slash");
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(dir.join("file"), "").unwrap();
    let got = expand_pathname(&format!("{}/*/", dir.display()), &ShellOptions::default()).unwrap();
    assert_eq!(got, vec![format!("{}/sub/", dir.display())]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shell_quote_handles_empty_single_quotes_and_controls() {
    assert_eq!(shell_quote(""), "''");
    assert_eq!(shell_quote("abc"), "'abc'");
    assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    assert_eq!(shell_quote("a\nb"), "$'a\\nb'");
}

#[test]
fn decode_ansi_c_ctrl_and_unicode() {
    assert_eq!(decode_ansi_c("\\cA\\e\\u4e2d"), "\x01\x1b中");
}

#[test]
fn brace_negative_numbers_and_descending_chars() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert_eq!(exp(&mut s, &["{-2..1}"]), vec!["-2", "-1", "0", "1"]);
    assert_eq!(exp(&mut s, &["{d..a}"]), vec!["d", "c", "b", "a"]);
}

#[test]
fn param_special_arrays_pipestatus_and_bash_rematch() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.pipestatus = vec![0, 1, 2];
    s.bash_rematch = vec!["full".into(), "g1".into()];
    assert_eq!(exp(&mut s, &["\"${PIPESTATUS[@]}\""]), vec!["0", "1", "2"]);
    assert_eq!(exp(&mut s, &["${BASH_REMATCH[1]}"]), vec!["g1"]);
}

#[test]
fn param_negative_array_index_and_arith_subscript() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_int_fast("i", 1).unwrap();
    s.scopes
        .set_indexed_array(
            "a",
            vec![
                (None, "zero".into()),
                (None, "one".into()),
                (None, "two".into()),
            ],
            false,
            false,
        )
        .unwrap();
    assert_eq!(exp(&mut s, &["${a[i+1]}", "${a[-1]}"]), vec!["two", "two"]);
}

#[test]
fn param_backtick_cmd_subst_unescapes() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    let mut cs = |_st: &mut ShellState, cmd: &str| Ok(cmd.to_owned());
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    let got = expand_words(&["`echo \\$HOME`".into()], &mut s, &mut cb).unwrap();
    assert_eq!(got, vec!["echo", "$HOME"]);
}

#[test]
fn param_bare_dollar_at_end_stays_literal() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert_eq!(exp(&mut s, &["$", "\"$\""]), vec!["$", "$"]);
}

#[test]
fn param_double_quote_backslash_rules() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert_eq!(
        exp(&mut s, &["\"\\$a \\\" \\\\ \\x\""]),
        vec!["$a \" \\ \\x"]
    );
}

#[test]
fn brace_invalid_zero_step_stays_literal() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert_eq!(exp(&mut s, &["{1..5..0}"]), vec!["{1..5..0}"]);
}

#[test]
fn brace_empty_alternatives_allowed() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert_eq!(exp(&mut s, &["file{,.bak}"]), vec!["file", "file.bak"]);
}

#[test]
fn param_nested_default_with_braces() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("FALLBACK", "ok".into()).unwrap();
    assert_eq!(exp(&mut s, &["${NOPE:-${FALLBACK}}"]), vec!["ok"]);
}

#[test]
fn param_strip_with_quoted_pattern_star_is_literal() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.set_var("V", "a*b*c".into()).unwrap();
    assert_eq!(exp(&mut s, &["${V#'a*'}"]), vec!["b*c"]);
}

#[test]
fn param_positional_double_digit() {
    let args: Vec<String> = (1..=12).map(|i| format!("p{i}")).collect();
    let mut s = ShellState::from_env("orsh".into(), args, false, false);
    assert_eq!(exp(&mut s, &["${10}", "${12}"]), vec!["p10", "p12"]);
}

#[test]
fn param_at_a_attribute_flags() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    s.scopes
        .declare_var(
            "EX",
            Some(crate::state::var::VarValue::Scalar("1".into())),
            crate::state::var::VarAttrs::from_bits(crate::state::var::VarAttrs::EXPORTED),
            crate::state::var::VarAttrs::empty(),
            true,
        )
        .unwrap();
    assert_eq!(exp(&mut s, &["${EX@a}"]), vec!["x"]);
}
