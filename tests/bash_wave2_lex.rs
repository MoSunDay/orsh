//! Wave 2 regression tests for Bash 5.2 lexer/parser/quoting/heredoc/comsub/O(N) glob subst.

use std::process::{Command, Stdio};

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
fn comsub_with_embedded_heredoc_and_eof_delim() {
    assert_matches_bash(
        r#"
e=$(cat <<EOF
contents
EOF)
echo "e=$e"
echo "$(
cat <<\)
hi_paren
))"
echo $(
cat <<< "comsub here-string"
)
"#,
    );
}

#[test]
fn comsub_subshells_and_multiarm_case() {
    assert_matches_bash(
        r#"
echo $((echo sub1); (echo sub2))
echo $(case b in (a) echo first;; b) echo second;; esac)
echo $(case a in a) echo one;; (b) echo two;; esac)
"#,
    );
}

#[test]
fn posix_dquoted_param_expansion_quoting_and_bare_lbrace() {
    assert_matches_bash(
        r#"
set -o posix
echo "1 ${IFS+'}'z}"
echo "2 foo ${IFS+'bar} baz"
echo "3 ${IFS+"}"z}"
echo "4 ${IFS+\"}\"z}"
echo "5 ${IFS+\"\}\"z}"
u=x
printf '<%s> ' "foo ${IFS+a"b$u{ {"{{\}b} c ${IFS+d{}} bar" ${IFS-e{}} baz; echo .
printf '<%s> ' ${IFS+foo "bar" baz}; echo .
key=value
echo "${IFS+'$key'} / ${IFS+'$key'}"
"#,
    );
}

#[test]
fn bare_negation_and_time_pipelines() {
    assert_matches_bash(
        r#"
!
echo $?
! !
echo $?
! ! ! true
echo $?
time ! echo a
echo $?
! time echo b
echo $?
"#,
    );
}

#[test]
fn posix2_set_quoting_and_backtick_line_continuation() {
    assert_matches_bash(
        r#"
SQUOTE="'"
VHASH=ab#cd
VHASH2=#abcd
set | grep -E '^(SQUOTE|VHASH|VHASH2)=' | sort
echo `echo 'foo\
bar'`
echo `echo "foo\
bar"`
"#,
    );
}

#[test]
fn fast_linear_glob_replacement_on_large_string() {
    assert_matches_bash(
        r#"
z="start"
for ((i=0; i<300; i++)); do z="$z;string$i"; done
x="${z//[^;]}"
echo "semis=${#x}"
y="${z//str/}"
echo "len=${#y}"
"#,
    );
}

#[test]
fn array_literal_syntax_error_recovers_with_rc_1() {
    assert_matches_bash(
        r#"
test=(first & second) 2>/dev/null
echo "rc=$?"
echo "after"
"#,
    );
}
