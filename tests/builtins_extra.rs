//! Integration tests for POSIX, Bash 5.2, and Zsh-compat builtins (part 2).

use std::process::Command;

fn run(script: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_orsh"))
        .args(["-c", script])
        .output()
        .expect("spawn orsh");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn true_false_colon_exit_codes() {
    assert_eq!(run("true").0, 0);
    assert_eq!(run(":").0, 0);
    assert_eq!(run("false").0, 1);
}

#[test]
fn printf_dynamic_star_width_and_char_code() {
    assert_eq!(run("printf '%*s' 5 hi"), (0, "   hi".into()));
    assert_eq!(run("printf '%d' \"'A\""), (0, "65".into()));
}

#[test]
fn printf_alt_hex_octal_and_plus_sign() {
    assert_eq!(
        run("printf '%#x %#X %#o %+d' 15 15 8 7"),
        (0, "0xf 0XF 010 +7".into())
    );
}

#[test]
fn printf_c_and_u_and_scientific() {
    assert_eq!(
        run("printf '%c %u %.1e' hello 123 12.5"),
        (0, "h 123 1.2e1".into())
    );
}

#[test]
fn read_default_reply_preserves_spaces() {
    assert_eq!(
        run("read -r <<< '  keep me  '; echo \"[$REPLY]\""),
        (0, "[  keep me  ]\n".into())
    );
}

#[test]
fn read_eof_returns_one() {
    assert_eq!(run("read -r x < /dev/null").0, 1);
}

#[test]
fn read_backslash_escaping_without_r() {
    assert_eq!(run("read x <<< 'a\\ b'; echo \"$x\""), (0, "a b\n".into()));
}

#[test]
fn test_empty_single_and_negated_args() {
    assert_eq!(run("test").0, 1);
    assert_eq!(run("test ''").0, 1);
    assert_eq!(run("test non_empty").0, 0);
    assert_eq!(run("test ! ''").0, 0);
}

#[test]
fn test_numeric_comparisons_all_six() {
    assert_eq!(
        run("test 5 -eq 5 && test 5 -ne 6 && test 4 -lt 5 && test 5 -le 5 && test 6 -gt 5 && test 5 -ge 5").0,
        0
    );
}

#[test]
fn test_var_set_and_option_flags() {
    assert_eq!(
        run("X=1; [ -v X ] && [ ! -v NO_SUCH_VAR_123 ] && echo ok"),
        (0, "ok\n".into())
    );
    assert_eq!(run("set -e; [ -o errexit ] && echo ok"), (0, "ok\n".into()));
}

#[test]
fn declare_p_prints_var_definition() {
    let (c, out) = run("declare -i NUM=9; declare -p NUM");
    assert_eq!(c, 0);
    assert!(out.contains("declare -i NUM="));
}

#[test]
fn declare_f_lists_defined_functions() {
    let (c, out) = run("my_demo_fn() { echo ok; }; declare -f my_demo_fn");
    assert_eq!(c, 0);
    assert!(out.contains("my_demo_fn"));
}

#[test]
fn declare_inline_array_and_assoc_literal() {
    assert_eq!(
        run("declare -a xs=(10 20 30); echo \"${#xs[@]}:${xs[2]}\""),
        (0, "3:30\n".into())
    );
    assert_eq!(
        run("declare -A mp=([a]=1 [b]=2); echo \"${mp[a]}:${mp[b]}\""),
        (0, "1:2\n".into())
    );
}

#[test]
fn export_minus_n_unexports_variable() {
    assert_eq!(
        run("export EX_TMP=hi; sh -c 'echo [$EX_TMP]'; export -n EX_TMP; sh -c 'echo [$EX_TMP]'"),
        (0, "[hi]\n[]\n".into())
    );
}

#[test]
fn set_plus_o_prints_reusable_options() {
    let (c, out) = run("set -o pipefail; set +o | /usr/bin/grep pipefail");
    assert_eq!((c, out.trim()), (0, "set -o pipefail"));
}

#[test]
fn set_positional_params_and_shift_out_of_range() {
    assert_eq!(run("set -- x y; shift 2; echo $#"), (0, "0\n".into()));
    assert_eq!(run("set -- x; shift 5 2>/dev/null").0, 1);
}

#[test]
fn shopt_p_and_o_modes() {
    let (c, out) = run("shopt -s extglob; shopt -p extglob");
    assert_eq!((c, out.trim()), (0, "shopt -s extglob"));
    let (c2, out2) = run("shopt -so pipefail; shopt -po pipefail");
    assert_eq!((c2, out2.trim()), (0, "shopt -s pipefail"));
}

#[test]
fn trap_list_and_clear_with_dash() {
    assert_eq!(run("trap -l | /usr/bin/grep -c SIGINT"), (0, "1\n".into()));
    assert_eq!(
        run("trap 'echo x' EXIT; trap - EXIT; trap -p"),
        (0, "".into())
    );
}

#[test]
fn type_all_and_path_only() {
    let (c, out) = run("type -p sh");
    assert_eq!(c, 0);
    assert!(out.trim().ends_with("/sh"));
}

#[test]
fn command_big_v_and_builtin_error_on_external() {
    let (c, out) = run("command -V echo");
    assert_eq!(c, 0);
    assert!(out.contains("builtin"));
    assert_eq!(run("builtin /bin/true 2>/dev/null").0, 1);
}

#[test]
fn cd_dirstack_negative_index_and_dirs_clear() {
    assert_eq!(
        run("cd / && pushd /tmp >/dev/null && cd -1 >/dev/null && pwd"),
        (0, "/\n".into())
    );
    assert_eq!(
        run("cd / && pushd /tmp >/dev/null && dirs -c && dirs | /usr/bin/wc -w")
            .1
            .trim(),
        "1"
    );
}

#[test]
fn pushd_without_args_swaps_top_two() {
    assert_eq!(
        run("cd / && pushd /tmp >/dev/null && pushd >/dev/null && pwd"),
        (0, "/\n".into())
    );
}

#[test]
fn getopts_clustered_short_flags_and_attached_arg() {
    let script = r#"
set -- -abfoo
out=""
while getopts "ab:" o; do out+="${o}:${OPTARG:-};"; done
echo "$out"
"#;
    assert_eq!(run(script), (0, "a:;b:foo;\n".into()));
}

#[test]
fn kill_list_and_disown_all() {
    assert_eq!(run("kill -l | /usr/bin/grep -c SIGTERM"), (0, "1\n".into()));
    assert_eq!(run("sleep 0.1 & disown -a; jobs"), (0, "".into()));
}

#[test]
fn help_ulimit_times_and_print_zsh_lines() {
    assert_eq!(run("help | /usr/bin/grep -c builtins"), (0, "1\n".into()));
    assert_eq!(run("ulimit").0, 0);
    assert_eq!(run("times").0, 0);
    assert_eq!(run("print -l a b"), (0, "a\nb\n".into()));
}

#[test]
fn bindkey_vi_and_emacs_switch_modes() {
    assert_eq!(
        run("bindkey -v; [ -o vi ] && bindkey -e && [ -o emacs ] && echo ok"),
        (0, "ok\n".into())
    );
}

#[test]
fn unsetopt_disables_option() {
    assert_eq!(run("setopt autocd; unsetopt autocd; shopt -q autocd").0, 1);
}
