//! Additional focused unit tests for `state`.

use crate::state::var::{dedup_preserve_order, VarAttrs, VarValue};
use crate::state::ShellState;

fn st() -> ShellState {
    ShellState::from_env("orsh".into(), vec!["p1".into(), "p2".into()], true, true)
}

#[test]
fn interactive_state_enables_monitor_and_aliases() {
    let s = st();
    assert!(s.options.interactive && s.options.monitor && s.options.expand_aliases && s.login);
}

#[test]
fn dedup_preserve_order_keeps_first_occurrence() {
    let v = vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()];
    assert_eq!(dedup_preserve_order(v), vec!["a", "b", "c"]);
}

#[test]
fn scope_depth_tracks_push_pop() {
    let mut s = st();
    assert_eq!(s.scopes.depth(), 1);
    s.scopes.push_frame();
    assert_eq!(s.scopes.depth(), 2);
    s.scopes.pop_frame();
    assert_eq!(s.scopes.depth(), 1);
    s.scopes.pop_frame(); // never pops global frame
    assert_eq!(s.scopes.depth(), 1);
}

#[test]
fn merged_entries_reflects_inner_override() {
    let mut s = st();
    s.set_var("M", "g".into()).unwrap();
    s.scopes.push_frame();
    s.scopes
        .set_local("M", Some(VarValue::Scalar("l".into())), VarAttrs::empty())
        .unwrap();
    assert_eq!(
        s.scopes
            .merged_entries()
            .get("M")
            .unwrap()
            .as_scalar_cow()
            .as_deref(),
        Some("l")
    );
}

#[test]
fn ifs_defaults_to_space_tab_newline() {
    let s = st();
    assert_eq!(s.ifs(), " \t\n");
}

#[test]
fn special_uid_euid_ppid_lineno_seconds_present() {
    let s = st();
    assert!(s.get_var_str("UID").is_some());
    assert!(s.get_var_str("EUID").is_some());
    assert!(s.get_var_str("PPID").is_some());
    assert_eq!(s.get_var_str("LINENO").as_deref(), Some("1"));
    assert!(s.get_var_str("SECONDS").is_some());
}

#[test]
fn setting_random_seeds_sequence() {
    let mut s = st();
    s.set_var("RANDOM", "12345".into()).unwrap();
    let a = s.get_var_str_mut("RANDOM").unwrap();
    s.set_var("RANDOM", "12345".into()).unwrap();
    let b = s.get_var_str_mut("RANDOM").unwrap();
    assert_eq!(a, b);
}

#[test]
fn setting_optind_resets_getopts_offset() {
    let mut s = st();
    s.getopts_char_off = 3;
    s.set_var("OPTIND", "1".into()).unwrap();
    assert_eq!(s.getopts_char_off, 0);
}

#[test]
fn indexed_array_all_elements_preserves_index_order() {
    let mut s = st();
    s.scopes
        .set_indexed_array(
            "x",
            vec![(Some(10), "ten".into()), (Some(2), "two".into())],
            false,
            false,
        )
        .unwrap();
    assert_eq!(
        s.scopes.get("x").unwrap().all_elements(),
        vec!["two", "ten"]
    );
}

#[test]
fn unset_nonexistent_var_succeeds_silently() {
    let mut s = st();
    assert!(s.scopes.unset_var("NO_SUCH_VAR_XYZ").is_ok());
}
