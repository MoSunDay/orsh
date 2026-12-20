//! Wave 2 regression tests for FD redirections, recursive `getopts`, `read -ruN`, `ulimit`,
//! process substitution `$!`, `{var}` dynamic FDs, and fork-safe `SavedRedirs`.

use std::process::{Command, Stdio};
use std::time::Instant;

fn orsh_bin() -> &'static str {
    env!("CARGO_BIN_EXE_orsh")
}

fn run_shell(shell: &str, script: &str) -> (i32, String) {
    let out = Command::new(shell)
        .args(["-c", script])
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .output()
        .expect("spawn shell");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn assert_matches_bash(script: &str) {
    let bash = run_shell("/usr/bin/bash", script);
    let orsh = run_shell(orsh_bin(), script);
    assert_eq!(orsh, bash, "script mismatch:\n{script}");
}

#[test]
fn recursive_getopts_restores_outer_char_offset() {
    assert_matches_bash(
        r#"
f() {
    typeset OPTIND=1
    typeset opt
    while getopts ":abcxyz" opt; do
        echo "opt:$opt"
        if [[ $opt = y ]]; then f -abc; fi
    done
}
f -xyz
"#,
    );
}

#[test]
fn read_attached_fd_flag_and_n_vs_big_n() {
    assert_matches_bash(
        r#"
while read -ru3 x; do
    echo "got:$x"
done 3< <(printf 'one\ntwo\n')
printf 'ab\ncd' | { read -n4 a; echo "n4:$a"; }
printf 'ab\ncd' | { read -N4 b; echo "N4:${b//$'\n'/|}"; }
"#,
    );
}

#[test]
fn ulimit_nofile_numeric_and_varfd_limit() {
    assert_matches_bash(
        r#"
n=$(ulimit -n)
(( n > 10 )) && echo "ok:$((n > 10))"
(
    ulimit -n 6
    unset v
    exec {v}</dev/null 2>/dev/null
    echo "v=${v-unset}"
)
"#,
    );
}

#[test]
fn varfd_open_dup_move_close_array_and_varredir_close() {
    assert_matches_bash(
        r#"
exec {v}<<EOF
alpha
beta
EOF
read -ru$v l1
read -ru$v l2
echo "$l1|$l2"
exec {v}<&-
exec {fd[0]}<&0
exec {fd[1]}>&1
exec {out_fd}>&${fd[1]}-
echo "via_array" >&$out_fd
exec {fd[0]}<&- {out_fd}>&-
shopt -s varredir_close
: {tmpfd}<>/dev/null
echo "closed_check" >&$tmpfd 2>/dev/null || echo "auto_closed"
"#,
    );
}

#[test]
fn procsub_wait_bang_and_exec_fd_persistence() {
    assert_matches_bash(
        r#"
cat <(exit 42) >/dev/null
wait "$!"
echo "rc=$?"
exec 4< <(echo persisted_subshell)
read -r line <&4
echo "fd4=$line"
exec 4<&-
"#,
    );
}

#[test]
fn async_devnull_stdin_and_enclosed_heredoc_stdin() {
    assert_matches_bash(
        r#"
for x in 1 2; do
    { read line; echo "$line"; } &
    wait
done <<EOF
first
second
EOF
/bin/cat &
wait
echo "cat_rc=$?"
"#,
    );
}

#[test]
fn redir_saved_fd_closed_in_background_subshell_without_hanging() {
    let t0 = Instant::now();
    assert_matches_bash(
        r#"
stuff() {
    c=7
    ( sleep 2 </dev/null >/dev/null 2>&1 & ) &
}
exec 3>&1
eval "$(
exec 4>&1 >&3 3>&-
{
    stuff 4>&-
    echo "c=$c" >&4
}
)"
echo "c=$c"
"#,
    );
    assert!(
        t0.elapsed().as_secs_f64() < 1.5,
        "command substitution waited on background sleep via leaked saved FD!"
    );
}
