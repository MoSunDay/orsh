//! Integration tests for POSIX, Bash 5.2, and Zsh-compat builtins (part 1).

use std::fs;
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
fn echo_flags_n_e_and_backslash_c() {
    assert_eq!(run("echo -n hi"), (0, "hi".into()));
    assert_eq!(run("echo -e 'a\\tb\\nc'"), (0, "a\tb\nc\n".into()));
    assert_eq!(run("echo -e 'hi\\ctrailing'"), (0, "hi".into()));
    assert_eq!(run("echo -E 'a\\nb'"), (0, "a\\nb\n".into()));
}

#[test]
fn printf_formats_numbers_strings_width_and_repeat() {
    assert_eq!(
        run("printf '%05d %-4s %x %X %o\\n' 42 hi 255 255 8"),
        (0, "00042 hi   ff FF 10\n".into())
    );
    assert_eq!(run("printf '[%s]' a b c"), (0, "[a][b][c]".into()));
    assert_eq!(
        run("printf '%.2f %.3s %%' 3.14159 hello"),
        (0, "3.14 hel %".into())
    );
}

#[test]
fn printf_v_assigns_variable_and_q_quotes() {
    assert_eq!(
        run("printf -v out 'x=%d' 7; echo \"$out\""),
        (0, "x=7\n".into())
    );
    assert_eq!(run("printf '%q' 'a b'"), (0, "'a b'".into()));
    assert_eq!(run("printf '%b' 'hi\\nthere'"), (0, "hi\nthere".into()));
}

#[test]
fn read_raw_ifs_multi_vars_and_array() {
    assert_eq!(
        run("read -r a b rest <<< '  one   two three  four  '; echo \"$a|$b|$rest\""),
        (0, "one|two|three  four\n".into())
    );
    assert_eq!(
        run("IFS=: read -r x y <<< 'foo:bar'; echo \"$x-$y\""),
        (0, "foo-bar\n".into())
    );
    assert_eq!(
        run("read -ra arr <<< 'p q r'; echo \"${#arr[@]}:${arr[1]}\""),
        (0, "3:q\n".into())
    );
    assert_eq!(
        run("read -r -n 3 ch <<< 'abcdef'; echo \"$ch\""),
        (0, "abc\n".into())
    );
    assert_eq!(
        run("read -r -d ',' part <<< 'hello,world'; echo \"$part\""),
        (0, "hello\n".into())
    );
}

#[test]
fn mapfile_reads_lines_with_t_s_n_origin() {
    assert_eq!(
        run("mapfile -t lines <<< $'a\\nb\\nc'; echo \"${#lines[@]}:${lines[0]}:${lines[2]}\""),
        (0, "3:a:c\n".into())
    );
    assert_eq!(
        run("readarray -t -s 1 -n 1 out <<< $'first\\nsecond\\nthird'; echo \"${#out[@]}:${out[0]}\""),
        (0, "1:second\n".into())
    );
}

#[test]
fn test_and_bracket_unary_binary_logic() {
    assert_eq!(run("[ -f /etc/hosts ] && echo ok"), (0, "ok\n".into()));
    assert_eq!(run("[ -d /tmp -a 5 -gt 2 ] && echo ok"), (0, "ok\n".into()));
    assert_eq!(
        run("test ! -z 'abc' -o 1 -eq 2 && echo ok"),
        (0, "ok\n".into())
    );
    assert_eq!(
        run("[ 'abc' = 'abc' ] && [ 'a' != 'b' ] && echo ok"),
        (0, "ok\n".into())
    );
    assert_eq!(
        run("test \\( 3 -le 3 -a 4 -ge 4 \\) && echo ok"),
        (0, "ok\n".into())
    );
    assert_eq!(run("[ 1 -eq 1").0, 2);
}

#[test]
fn declare_integer_upper_lower_assoc_and_readonly() {
    assert_eq!(run("declare -i n=2+3*4; n+=6; echo $n"), (0, "20\n".into()));
    assert_eq!(
        run("declare -u up=hello; declare -l lo=WORLD; echo \"$up $lo\""),
        (0, "HELLO world\n".into())
    );
    assert_eq!(
        run("declare -A m; m[k]=val; echo \"${m[k]}\""),
        (0, "val\n".into())
    );
    assert_eq!(
        run("readonly R=1; R=2 2>/dev/null; echo $R"),
        (0, "1\n".into())
    );
}

#[test]
fn typeset_unique_path_dedups_and_syncs_env() {
    assert_eq!(
        run("typeset -U path; path=(/x /y /x /z); echo \"$PATH\""),
        (0, "/x:/y:/z\n".into())
    );
}

#[test]
fn let_and_unset_var_func_elem() {
    assert_eq!(
        run("let 'a = 5 + 7' 'b = a * 2'; echo \"$a $b\""),
        (0, "12 24\n".into())
    );
    assert_eq!(run("let '0'").0, 1);
    assert_eq!(
        run("arr=(a b c); unset 'arr[1]'; echo \"${arr[@]}\""),
        (0, "a c\n".into())
    );
    assert_eq!(run("f() { echo hi; }; unset -f f; type -t f").0, 1);
}

#[test]
fn alias_unalias_and_expand_aliases_in_script() {
    assert_eq!(
        run("shopt -s expand_aliases; alias greet='echo hello'; greet world"),
        (0, "hello world\n".into())
    );
    assert_eq!(run("alias a=1; unalias a; alias a 2>/dev/null").0, 1);
    assert_eq!(run("alias a=1 b=2; unalias -a; alias"), (0, "".into()));
}

#[test]
fn cd_pwd_pushd_popd_dirs_work() {
    assert_eq!(run("cd /tmp && pwd -P"), (0, "/tmp\n".into()));
    assert_eq!(
        run("cd / && cd /tmp && cd - >/dev/null && pwd"),
        (0, "/\n".into())
    );
    assert_eq!(
        run("cd / && pushd /tmp >/dev/null && popd >/dev/null && pwd"),
        (0, "/\n".into())
    );
    assert_eq!(
        run("cd / && pushd /tmp >/dev/null && dirs -v | /usr/bin/wc -l")
            .1
            .trim(),
        "2"
    );
}

#[test]
fn source_executes_file_with_positional_args_and_return() {
    let p = std::env::temp_dir().join(format!("orsh_src_it_{}.sh", std::process::id()));
    fs::write(
        &p,
        "SOURCED_VAR=\"got:$1:$2\"\nreturn 0\necho unreachable\n",
    )
    .unwrap();
    let res = run(&format!(
        "source '{}' alpha beta; echo \"$SOURCED_VAR\"",
        p.display()
    ));
    let _ = fs::remove_file(&p);
    assert_eq!(res, (0, "got:alpha:beta\n".into()));
}

#[test]
fn getopts_parses_flags_args_and_silent_mode() {
    let script = r#"
set -- -a -b val -c rest
out=""
while getopts ":ab:c" opt; do
  out+="${opt}(${OPTARG:-});"
done
shift $((OPTIND - 1))
echo "${out}|$1"
"#;
    assert_eq!(run(script), (0, "a();b(val);c();|rest\n".into()));
}

#[test]
fn getopts_reports_missing_arg_and_unknown_opt_in_silent_mode() {
    let script = r#"
set -- -z -b
out=""
while getopts ":b:" opt; do
  out+="${opt}:${OPTARG};"
done
echo "$out"
"#;
    assert_eq!(run(script), (0, "?:z;::b;\n".into()));
}

#[test]
fn type_command_and_builtin_bypass_functions() {
    assert_eq!(run("type -t echo"), (0, "builtin\n".into()));
    assert_eq!(run("type -t if"), (0, "keyword\n".into()));
    assert_eq!(run("f() { :; }; type -t f"), (0, "function\n".into()));
    assert_eq!(
        run("echo() { builtin echo \"WRAPPED:$*\"; }; echo hi; command echo raw"),
        (0, "WRAPPED:hi\nraw\n".into())
    );
    assert_eq!(run("command -v echo"), (0, "echo\n".into()));
    assert_eq!(
        run("command -v sh | /usr/bin/grep -c '/sh$'"),
        (0, "1\n".into())
    );
}

#[test]
fn set_shopt_umask_hash_and_trap_list() {
    assert_eq!(
        run("shopt -s globstar; shopt -q globstar && echo on"),
        (0, "on\n".into())
    );
    assert_eq!(run("shopt -u globstar; shopt -q globstar").0, 1);
    assert_eq!(run("umask 0027; umask"), (0, "0027\n".into()));
    assert_eq!(run("umask 0022; umask -S"), (0, "u=rwx,g=rx,o=rx\n".into()));
    assert_eq!(
        run("hash -r; hash sh; hash | /usr/bin/grep -c sh"),
        (0, "1\n".into())
    );
    assert_eq!(
        run("trap 'echo bye' EXIT; trap -p | /usr/bin/grep -c EXIT"),
        (0, "1\nbye\n".into())
    );
}

#[test]
fn zsh_compat_builtins_zle_bindkey_setopt_print() {
    assert_eq!(
        run("xconsoler_invoke() { zle -I; zle reset-prompt }; zle -N xconsoler_invoke; bindkey '^g' xconsoler_invoke; bindkey"),
        (0, "\"^g\" xconsoler_invoke\n".into())
    );
    assert_eq!(
        run("setopt autocd null_glob; shopt -q autocd && shopt -q nullglob && echo ok"),
        (0, "ok\n".into())
    );
    assert_eq!(run("print -r -n 'hello'"), (0, "hello".into()));
}

#[test]
fn jobs_kill_disown_and_exec_subshell() {
    assert_eq!(
        run("sleep 0.2 & jobs -p | /usr/bin/wc -l; wait").1.trim(),
        "1"
    );
    assert_eq!(run("sleep 5 & pid=$!; kill -TERM $pid; wait $pid").0, 143);
    assert_eq!(run("( exec /bin/echo replaced )"), (0, "replaced\n".into()));
}
