//! Wave 2 regression tests for `shopt -s lastpipe`, `declare -f`/`type` AST printing,
//! `export -f` (`BASH_FUNC_fn%%` + Shellshock CVE protection), and `coproc`.

use std::process::{Command, Stdio};

fn orsh_bin() -> &'static str {
    env!("CARGO_BIN_EXE_orsh")
}

fn run_shell(shell: &str, script: &str) -> (i32, String) {
    let out = Command::new(shell)
        .args(["-c", script])
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .env("THIS_SH", shell)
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
fn lastpipe_runs_final_stage_in_current_shell_and_preserves_pipestatus() {
    assert_matches_bash(
        r#"
shopt -s lastpipe
unset foo tot
echo a b c | read foo
echo "foo=$foo"
declare -i tot=0
printf "%d\n" 1 2 3 4 | while read n; do tot+=$n; done
echo "tot=$tot"
exit 42 | false
echo "$? -- ${PIPESTATUS[@]}"
set -o pipefail
true | false | true
echo "$? -- ${PIPESTATUS[@]}"
"#,
    );
}

#[test]
fn declare_f_and_type_print_reparseable_function_source() {
    assert_matches_bash(
        r#"
foo() {
    echo "hello $1"
}
eval "$(declare -f foo | sed 's:foo:bar:')"
bar world
type -t bar
declare -F bar
"#,
    );
}

#[test]
fn export_func_roundtrip_and_shellshock_cve_rejected() {
    assert_matches_bash(
        r#"
greet() {
    echo "exported:$1"
}
export -f greet
"$THIS_SH" -c 'greet ok1'
foo-a() {
    echo "dash_ok"
}
export -f foo-a
"$THIS_SH" -c 'foo-a'
export -fn greet
"$THIS_SH" -c 'type -t greet || echo unexported'
"#,
    );

    // Shellshock CVE-2014-6271 & CVE-2014-7169 & bash43-030: MUST NOT execute injected payload!
    let cve = Command::new(orsh_bin())
        .args(["-c", "foo 2>/dev/null; echo safe"])
        .env("BASH_FUNC_foo%%", "() { echo pwned; } ; echo BAD_INJECTED")
        .env("BASH_FUNC_#bad%%", "() { :; }\nfoo() { echo bad2; }")
        .stdin(Stdio::null())
        .output()
        .expect("run cve check");
    let out = String::from_utf8_lossy(&cve.stdout);
    assert_eq!(out, "safe\n", "Shellshock injection leaked: {out}");
}

#[test]
fn coproc_default_and_named_bidirectional_pipes() {
    assert_matches_bash(
        r#"
coproc { echo "from_default"; }
read line <&${COPROC[0]}
echo "got:$line"
wait $COPROC_PID
echo "rc=$?"

coproc ECHOER { read x; echo "echo:$x"; }
echo "ping" >&${ECHOER[1]}
read resp <&${ECHOER[0]}
echo "resp:$resp"
wait $ECHOER_PID
echo "rc2=$?"
"#,
    );
}
