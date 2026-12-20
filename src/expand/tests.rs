//! Unit tests for Bash 7-stage expansion: braces, tilde, parameters, arrays, and slicing.

use std::collections::BTreeMap;

use crate::expand::{
    expand_heredoc_body, expand_word_nosplit, expand_words, noop_cmd_subst, noop_proc_subst,
    ExpandCallbacks,
};
use crate::state::var::{VarAttrs, VarValue};
use crate::state::ShellState;

fn make_state() -> ShellState {
    let mut s = ShellState::from_env(
        "orsh".into(),
        vec!["a b".into(), "c".into(), "".into()],
        false,
        false,
    );
    s.set_var("HOME", "/home/testuser".into()).unwrap();
    s.set_var("PWD", "/work/proj".into()).unwrap();
    s.set_var("OLDPWD", "/work/old".into()).unwrap();
    s.set_var("X", "hello_world_hello".into()).unwrap();
    s.set_var("EMPTY", "".into()).unwrap();
    s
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

fn exp1(s: &mut ShellState, w: &str) -> String {
    let mut cs = noop_cmd_subst;
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    expand_word_nosplit(w, s, &mut cb).unwrap()
}

#[test]
fn brace_comma_list_and_cartesian_product() {
    let mut s = make_state();
    assert_eq!(exp(&mut s, &["a{1,2}b"]), vec!["a1b", "a2b"]);
    assert_eq!(exp(&mut s, &["{x,y}{1,2}"]), vec!["x1", "x2", "y1", "y2"]);
}

#[test]
fn brace_numeric_and_zero_padded_sequences() {
    let mut s = make_state();
    assert_eq!(exp(&mut s, &["{1..5}"]), vec!["1", "2", "3", "4", "5"]);
    assert_eq!(exp(&mut s, &["{5..1..2}"]), vec!["5", "3", "1"]);
    assert_eq!(exp(&mut s, &["{01..03}"]), vec!["01", "02", "03"]);
}

#[test]
fn brace_char_sequence_and_nested_braces() {
    let mut s = make_state();
    assert_eq!(exp(&mut s, &["{a..e..2}"]), vec!["a", "c", "e"]);
    assert_eq!(exp(&mut s, &["{a,{b,c}}"]), vec!["a", "b", "c"]);
}

#[test]
fn brace_ignores_quoted_and_param_braces() {
    let mut s = make_state();
    assert_eq!(
        exp(&mut s, &["\"{a,b}\"", "${X:-a,b}"]),
        vec!["{a,b}", "hello_world_hello"]
    );
}

#[test]
fn tilde_home_pwd_oldpwd_and_assignment_colon() {
    let mut s = make_state();
    assert_eq!(exp(&mut s, &["~/bin"]), vec!["/home/testuser/bin"]);
    assert_eq!(exp(&mut s, &["~+/src"]), vec!["/work/proj/src"]);
    assert_eq!(exp(&mut s, &["~-/old"]), vec!["/work/old/old"]);
    assert_eq!(exp1(&mut s, "~/a:~/b"), "/home/testuser/a:/home/testuser/b");
}

#[test]
fn param_default_assign_alt_error_operators() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "${UNSET:-def}"), "def");
    assert_eq!(exp1(&mut s, "${EMPTY:-def}"), "def");
    assert_eq!(exp1(&mut s, "${EMPTY-def}"), "");
    assert_eq!(exp1(&mut s, "${X:+alt}"), "alt");
    assert_eq!(exp1(&mut s, "${EMPTY:+alt}"), "");
    assert_eq!(exp1(&mut s, "${EMPTY+alt}"), "alt");
    assert_eq!(exp1(&mut s, "${NEWVAR:=init}"), "init");
    assert_eq!(s.get_var_str("NEWVAR").as_deref(), Some("init"));
}

#[test]
fn param_error_operator_returns_err() {
    let mut s = make_state();
    let mut cs = noop_cmd_subst;
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    assert!(expand_word_nosplit("${UNSET:?boom}", &mut s, &mut cb).is_err());
}

#[test]
fn param_length_scalar_and_arrays() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "${#X}"), "17");
    assert_eq!(exp1(&mut s, "${#@}"), "3");
    s.scopes
        .set_indexed_array(
            "arr",
            vec![(None, "aa".into()), (None, "bbb".into())],
            false,
            false,
        )
        .unwrap();
    assert_eq!(exp1(&mut s, "${#arr[@]}"), "2");
    assert_eq!(exp1(&mut s, "${#arr[1]}"), "3");
}

#[test]
fn param_substring_slicing_positive_and_negative() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "${X:6}"), "world_hello");
    assert_eq!(exp1(&mut s, "${X:6:5}"), "world");
    assert_eq!(exp1(&mut s, "${X: -5}"), "hello");
    assert_eq!(exp1(&mut s, "${X:6:-6}"), "world");
}

#[test]
fn param_prefix_and_suffix_stripping() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "${X#*_}"), "world_hello");
    assert_eq!(exp1(&mut s, "${X##*_}"), "hello");
    assert_eq!(exp1(&mut s, "${X%_*}"), "hello_world");
    assert_eq!(exp1(&mut s, "${X%%_*}"), "hello");
}

#[test]
fn param_pattern_substitution_modes() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "${X/hello/HI}"), "HI_world_hello");
    assert_eq!(exp1(&mut s, "${X//hello/HI}"), "HI_world_HI");
    assert_eq!(exp1(&mut s, "${X/#hello/START}"), "START_world_hello");
    assert_eq!(exp1(&mut s, "${X/%hello/END}"), "hello_world_END");
    assert_eq!(exp1(&mut s, "${X/#world/NO}"), "hello_world_hello");
}

#[test]
fn param_case_modification_operators() {
    let mut s = make_state();
    s.set_var("W", "hElLo".into()).unwrap();
    assert_eq!(exp1(&mut s, "${W^}"), "HElLo");
    assert_eq!(exp1(&mut s, "${W^^}"), "HELLO");
    assert_eq!(exp1(&mut s, "${W,}"), "hElLo");
    assert_eq!(exp1(&mut s, "${W,,}"), "hello");
    assert_eq!(exp1(&mut s, "${W^^[el]}"), "hELLo");
}

#[test]
fn param_transform_operators_q_u_l_a() {
    let mut s = make_state();
    s.set_var("MSG", "hi 'there'".into()).unwrap();
    assert_eq!(exp1(&mut s, "${MSG@Q}"), "'hi '\\''there'\\'''");
    assert_eq!(exp1(&mut s, "${MSG@U}"), "HI 'THERE'");
    assert_eq!(exp1(&mut s, "${MSG@L}"), "hi 'there'");
    assert_eq!(exp1(&mut s, "${MSG@u}"), "Hi 'there'");
}

#[test]
fn param_indirect_prefix_and_array_keys() {
    let mut s = make_state();
    s.set_var("PTR", "X".into()).unwrap();
    assert_eq!(exp1(&mut s, "${!PTR}"), "hello_world_hello");
    s.set_var("PRE_A", "1".into()).unwrap();
    s.set_var("PRE_B", "2".into()).unwrap();
    assert_eq!(exp(&mut s, &["\"${!PRE_@}\""]), vec!["PRE_A", "PRE_B"]);
    s.scopes
        .set_indexed_array(
            "a",
            vec![(Some(2), "x".into()), (Some(9), "y".into())],
            false,
            false,
        )
        .unwrap();
    assert_eq!(exp(&mut s, &["\"${!a[@]}\""]), vec!["2", "9"]);
}

#[test]
fn assoc_array_expansion_and_keys() {
    let mut s = make_state();
    let mut m = BTreeMap::new();
    m.insert("k1".into(), "v1".into());
    m.insert("k2".into(), "v2".into());
    s.scopes
        .declare_var(
            "am",
            Some(VarValue::Assoc(m)),
            VarAttrs::empty(),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    assert_eq!(exp1(&mut s, "${am[k1]}"), "v1");
    assert_eq!(exp(&mut s, &["\"${!am[@]}\""]), vec!["k1", "k2"]);
    assert_eq!(exp(&mut s, &["\"${am[@]}\""]), vec!["v1", "v2"]);
}

#[test]
fn array_elementwise_strip_and_slice() {
    let mut s = make_state();
    s.scopes
        .set_indexed_array(
            "fs",
            vec![
                (None, "a.rs".into()),
                (None, "b.rs".into()),
                (None, "c.rs".into()),
            ],
            false,
            false,
        )
        .unwrap();
    assert_eq!(exp(&mut s, &["\"${fs[@]%.rs}\""]), vec!["a", "b", "c"]);
    assert_eq!(exp(&mut s, &["\"${fs[@]:1:2}\""]), vec!["b.rs", "c.rs"]);
}

#[test]
fn quoted_at_vs_star_semantics() {
    let mut s = make_state();
    assert_eq!(exp(&mut s, &["\"$@\""]), vec!["a b", "c", ""]);
    assert_eq!(exp(&mut s, &["\"$*\""]), vec!["a b c "]);
    s.set_var("IFS", ",".into()).unwrap();
    assert_eq!(exp(&mut s, &["\"$*\""]), vec!["a b,c,"]);
}

#[test]
fn quoted_at_empty_produces_zero_words_but_empty_quotes_keep_one() {
    let mut s = ShellState::from_env("orsh".into(), vec![], false, false);
    assert!(exp(&mut s, &["\"$@\""]).is_empty());
    assert_eq!(exp(&mut s, &["\"\""]), vec![""]);
    assert!(exp(&mut s, &["$UNSET"]).is_empty());
}

#[test]
fn heredoc_expansion_keeps_quotes_literal() {
    let mut s = make_state();
    let mut cs = |_st: &mut ShellState, cmd: &str| Ok(format!("OUT({cmd})"));
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    let out = expand_heredoc_body("say '$X' \"$((1+2))\" $(hi) \\$X\n", &mut s, &mut cb).unwrap();
    assert_eq!(out, "say 'hello_world_hello' \"3\" OUT(hi) $X\n");
}

#[test]
fn arith_and_cmd_and_proc_subst_inside_word() {
    let mut s = make_state();
    let mut cs = |_st: &mut ShellState, cmd: &str| Ok(format!("[{cmd}]"));
    let mut ps = |_st: &mut ShellState, cmd: &str, is_in: bool| {
        Ok(format!(
            "/dev/fd/{}:{}",
            if is_in { "in" } else { "out" },
            cmd
        ))
    };
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    let words = vec![
        "val=$((2+3*4))".into(),
        "x=$(echo ok)".into(),
        "<(ls)".into(),
    ];
    let got = expand_words(&words, &mut s, &mut cb).unwrap();
    assert_eq!(got, vec!["val=14", "x=[echo", "ok]", "/dev/fd/in:ls"]);
}

#[test]
fn nounset_rejects_unset_var_but_allows_default() {
    let mut s = make_state();
    s.options.nounset = true;
    let mut cs = noop_cmd_subst;
    let mut ps = noop_proc_subst;
    let mut cb = ExpandCallbacks {
        cmd_subst: &mut cs,
        proc_subst: &mut ps,
    };
    assert!(expand_word_nosplit("$MISSING", &mut s, &mut cb).is_err());
    assert_eq!(
        expand_word_nosplit("${MISSING:-ok}", &mut s, &mut cb).unwrap(),
        "ok"
    );
}

#[test]
fn ansi_c_dollar_single_quote_escapes() {
    let mut s = make_state();
    assert_eq!(exp1(&mut s, "$'a\\nb\\tc\\x41\\u0042\\060'"), "a\nb\tcAB0");
}
