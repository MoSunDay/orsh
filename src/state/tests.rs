//! Unit tests for `state` (scopes, arrays, attributes, special params, options, `path`/`PATH` tie).

use std::collections::BTreeMap;

use crate::state::var::{VarAttrs, VarEntry, VarValue};
use crate::state::ShellState;

fn make_state() -> ShellState {
    ShellState::from_env(
        "orsh".into(),
        vec!["a".into(), "b".into(), "c".into()],
        false,
        false,
    )
}

#[test]
fn scalar_and_fast_int_variables() {
    let mut st = make_state();
    st.set_var("FOO", "bar".into()).unwrap();
    assert_eq!(st.get_var_str("FOO").as_deref(), Some("bar"));
    st.set_int_fast("N", 42).unwrap();
    assert_eq!(st.get_int_fast("N"), Some(42));
    assert_eq!(st.get_var_str("N").as_deref(), Some("42"));
}

#[test]
fn dynamic_local_scoping_restores_outer() {
    let mut st = make_state();
    st.set_var("X", "global".into()).unwrap();
    st.scopes.push_frame();
    st.scopes
        .set_local(
            "X",
            Some(VarValue::Scalar("local1".into())),
            VarAttrs::empty(),
        )
        .unwrap();
    assert_eq!(st.get_var_str("X").as_deref(), Some("local1"));
    st.set_var("X", "local_mutated".into()).unwrap();
    assert_eq!(st.get_var_str("X").as_deref(), Some("local_mutated"));
    st.scopes.pop_frame();
    assert_eq!(st.get_var_str("X").as_deref(), Some("global"));
}

#[test]
fn readonly_blocks_overwrite_and_unset() {
    let mut st = make_state();
    let ro = VarAttrs::from_bits(VarAttrs::READONLY);
    st.scopes
        .declare_var(
            "RO",
            Some(VarValue::Scalar("fixed".into())),
            ro,
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    assert!(st.set_var("RO", "new".into()).is_err());
    assert!(st.scopes.unset_var("RO").is_err());
    assert_eq!(st.get_var_str("RO").as_deref(), Some("fixed"));
}

#[test]
fn indexed_array_negative_subscript_and_append() {
    let mut st = make_state();
    st.scopes
        .set_indexed_array(
            "arr",
            vec![
                (None, "x".into()),
                (None, "y".into()),
                (Some(5), "z".into()),
            ],
            false,
            false,
        )
        .unwrap();
    let e = st.scopes.get("arr").unwrap();
    assert_eq!(e.get_indexed(0).as_deref(), Some("x"));
    assert_eq!(e.get_indexed(-1).as_deref(), Some("z"));
    assert_eq!(e.get_indexed(-5).as_deref(), Some("y"));
    assert_eq!(e.elem_count(), 3);
    assert_eq!(e.all_keys(), vec!["0", "1", "5"]);
    st.scopes
        .set_indexed_array("arr", vec![(None, "w".into())], true, false)
        .unwrap();
    assert_eq!(
        st.scopes.get("arr").unwrap().get_indexed(6).as_deref(),
        Some("w")
    );
}

#[test]
fn associative_array_set_get_and_unset() {
    let mut st = make_state();
    st.scopes
        .declare_var(
            "map",
            Some(VarValue::Assoc(BTreeMap::new())),
            VarAttrs::empty(),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.scopes
        .set_array_elem("map", "host", None, "node03".into(), false)
        .unwrap();
    st.scopes
        .set_array_elem("map", "host", None, ".lan".into(), true)
        .unwrap();
    assert_eq!(
        st.scopes.get("map").unwrap().get_assoc("host"),
        Some("node03.lan")
    );
    st.scopes.unset_elem("map", "host", None).unwrap();
    assert_eq!(st.scopes.get("map").unwrap().get_assoc("host"), None);
}

#[test]
fn nameref_resolves_target_variable() {
    let mut st = make_state();
    st.set_var("target", "hello".into()).unwrap();
    st.scopes
        .declare_var(
            "refv",
            Some(VarValue::Scalar("target".into())),
            VarAttrs::from_bits(VarAttrs::NAMEREF),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    assert_eq!(st.get_var_str("refv").as_deref(), Some("hello"));
    st.set_var("refv", "world".into()).unwrap();
    assert_eq!(st.get_var_str("target").as_deref(), Some("world"));
}

#[test]
fn case_attributes_lower_and_upper() {
    let mut st = make_state();
    st.scopes
        .declare_var(
            "LO",
            None,
            VarAttrs::from_bits(VarAttrs::LOWERCASE),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.set_var("LO", "HeLLo".into()).unwrap();
    assert_eq!(st.get_var_str("LO").as_deref(), Some("hello"));
    st.scopes
        .declare_var(
            "UP",
            None,
            VarAttrs::from_bits(VarAttrs::UPPERCASE),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.set_var("UP", "HeLLo".into()).unwrap();
    assert_eq!(st.get_var_str("UP").as_deref(), Some("HELLO"));
}

#[test]
fn zsh_unique_path_array_syncs_with_env_path() {
    let mut st = make_state();
    st.scopes
        .declare_var(
            "path",
            None,
            VarAttrs::from_bits(VarAttrs::UNIQUE),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.scopes
        .set_indexed_array(
            "path",
            vec![
                (None, "/opt/fzf/bin".into()),
                (None, "/usr/bin".into()),
                (None, "/opt/fzf/bin".into()),
            ],
            false,
            false,
        )
        .unwrap();
    assert_eq!(
        st.get_var_str("PATH").as_deref(),
        Some("/opt/fzf/bin:/usr/bin")
    );
    assert_eq!(
        st.scopes.get("path").unwrap().all_elements(),
        vec!["/opt/fzf/bin", "/usr/bin"]
    );
}

#[test]
fn special_params_and_random_and_export_cstrings() {
    let mut st = make_state();
    st.last_status = 7;
    st.last_bg_pid = Some(999);
    assert_eq!(st.get_var_str("?").as_deref(), Some("7"));
    assert_eq!(st.get_var_str("!").as_deref(), Some("999"));
    assert_eq!(st.get_var_str("#").as_deref(), Some("3"));
    assert_eq!(st.get_var_str("1").as_deref(), Some("a"));
    assert_eq!(st.get_var_str("0").as_deref(), Some("orsh"));
    let r1 = st.get_var_str_mut("RANDOM").unwrap();
    let r2 = st.get_var_str_mut("RANDOM").unwrap();
    assert!(r1.parse::<u32>().unwrap() < 32768 && r1 != r2);
    st.scopes
        .declare_var(
            "MY_EXP",
            Some(VarValue::Scalar("ok".into())),
            VarAttrs::from_bits(VarAttrs::EXPORTED),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    let envs = st.export_env_cstrings(&[("TMP_OVERRIDE".into(), "1".into())]);
    assert!(envs.iter().any(|c| c.to_str() == Ok("MY_EXP=ok")));
    assert!(envs.iter().any(|c| c.to_str() == Ok("TMP_OVERRIDE=1")));
}

#[test]
fn options_and_shopt_flags_work() {
    let mut st = make_state();
    st.options.set_short_flag('e', true).unwrap();
    st.options.set_short_flag('u', true).unwrap();
    st.options.set_named_option("pipefail", true).unwrap();
    st.options.set_shopt("globstar", true).unwrap();
    let f = st.options.flags_string();
    assert!(f.contains('e') && f.contains('u') && st.options.pipefail && st.options.globstar);
    assert!(st.options.set_short_flag('Z', true).is_err());
    assert!(st.options.set_shopt("invalid_opt", true).is_err());
}

#[test]
fn integer_append_unset_and_pwd_update() {
    let mut st = make_state();
    st.scopes
        .declare_var(
            "CNT",
            Some(VarValue::IntFast(10)),
            VarAttrs::from_bits(VarAttrs::INTEGER),
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.scopes.set_scalar("CNT", "25".into(), false).unwrap();
    assert_eq!(st.get_int_fast("CNT"), Some(25));
    st.update_pwd("/tmp".into());
    assert_eq!(st.get_var_str("PWD").as_deref(), Some("/tmp"));
    st.scopes.unset_var("CNT").unwrap();
    assert_eq!(st.get_var_str("CNT"), None);
}

#[test]
fn var_attrs_flag_chars_and_append() {
    let a = VarAttrs::from_bits(VarAttrs::EXPORTED | VarAttrs::INTEGER | VarAttrs::READONLY);
    assert_eq!(a.flag_chars(false, false), "irx");
    assert_eq!(VarAttrs::empty().flag_chars(true, false), "a");
    assert_eq!(VarAttrs::empty().flag_chars(false, true), "A");
    let mut e = VarEntry::scalar("hi".into(), VarAttrs::empty());
    e.append_scalar("!");
    assert_eq!(e.as_scalar_cow().as_deref(), Some("hi!"));
    let mut ei = VarEntry::int_fast(5, VarAttrs::from_bits(VarAttrs::INTEGER));
    ei.append_scalar("7");
    assert_eq!(ei.as_i64(), Some(12));
}

#[test]
fn nested_local_scopes_and_unset_reveal() {
    let mut st = make_state();
    st.set_var("V", "L0".into()).unwrap();
    st.scopes.push_frame();
    st.scopes
        .set_local("V", Some(VarValue::Scalar("L1".into())), VarAttrs::empty())
        .unwrap();
    st.scopes.push_frame();
    st.scopes
        .set_local("V", Some(VarValue::Scalar("L2".into())), VarAttrs::empty())
        .unwrap();
    assert_eq!(st.get_var_str("V").as_deref(), Some("L2"));
    st.scopes.unset_var("V").unwrap();
    assert_eq!(st.get_var_str("V").as_deref(), Some("L1"));
    st.scopes.pop_frame();
    st.scopes.pop_frame();
    assert_eq!(st.get_var_str("V").as_deref(), Some("L0"));
}

#[test]
fn array_unset_elem_and_scalar_promotion() {
    let mut st = make_state();
    st.scopes
        .set_indexed_array(
            "a",
            vec![(None, "p".into()), (None, "q".into())],
            false,
            false,
        )
        .unwrap();
    assert_eq!(st.scopes.get("a").unwrap().get_indexed(-5), None);
    st.scopes.unset_elem("a", "0", Some(0)).unwrap();
    assert_eq!(st.scopes.get("a").unwrap().get_indexed(0), None);
    st.set_var("s", "zero".into()).unwrap();
    st.scopes
        .set_array_elem("s", "2", Some(2), "two".into(), false)
        .unwrap();
    assert_eq!(
        st.scopes.get("s").unwrap().get_indexed(2).as_deref(),
        Some("two")
    );
}

#[test]
fn allexport_path_hash_and_options_vi_emacs() {
    let mut st = make_state();
    st.options.allexport = true;
    st.set_var("AUTO_EX", "yes".into()).unwrap();
    assert!(st.scopes.get("AUTO_EX").unwrap().attrs.is_exported());
    st.cmd_hash.insert("ls".into(), "/bin/ls".into());
    st.set_var("PATH", "/a:/b:/c".into()).unwrap();
    assert!(st.cmd_hash.is_empty());
    assert_eq!(
        st.scopes.get("path").unwrap().all_elements(),
        vec!["/a", "/b", "/c"]
    );
    st.options.set_named_option("vi", true).unwrap();
    assert!(st.options.vi_mode && !st.options.emacs_mode);
    st.options.set_named_option("emacs", true).unwrap();
    assert!(st.options.emacs_mode && !st.options.vi_mode);
}

#[test]
fn options_list_declare_clear_and_special_arrays() {
    let mut st = make_state();
    assert_eq!(st.options.get_named_option("hashall"), Some(true));
    assert!(!st.options.list_named_options().is_empty() && !st.options.list_shopts().is_empty());
    let er = VarAttrs::from_bits(VarAttrs::EXPORTED | VarAttrs::READONLY);
    st.scopes
        .declare_var(
            "D",
            Some(VarValue::Scalar("v".into())),
            er,
            VarAttrs::empty(),
            true,
        )
        .unwrap();
    st.scopes
        .declare_var(
            "D",
            None,
            VarAttrs::empty(),
            VarAttrs::from_bits(VarAttrs::EXPORTED),
            true,
        )
        .unwrap();
    assert!(!st.scopes.get("D").unwrap().attrs.is_exported());
    assert!(st
        .scopes
        .declare_var(
            "D",
            None,
            VarAttrs::empty(),
            VarAttrs::from_bits(VarAttrs::READONLY),
            true
        )
        .is_err());
    st.pipestatus = vec![1, 0];
    st.func_names.push("myfn".into());
    st.bash_rematch = vec!["abc".into(), "b".into()];
    assert_eq!(st.get_var_str("PIPESTATUS").as_deref(), Some("1"));
    assert_eq!(st.get_var_str("FUNCNAME").as_deref(), Some("myfn"));
    assert_eq!(st.get_var_str("BASH_REMATCH").as_deref(), Some("abc"));
    st.set_var("ZSH_THEME", "ys".into()).unwrap();
    assert_eq!(st.zsh_theme, "ys");
}
