//! Wave 2 regression tests for `printf '%(fmt)T'` & `-v arr[idx]`, `local -`, full Bash 5.2
//! `shopt` registry, `dirs`/`pushd`/`popd +N/-N/-n`, `mapfile -C/-c`, and `wait -n`/`-p`.

use std::process::{Command, Stdio};

fn orsh_bin() -> &'static str {
    env!("CARGO_BIN_EXE_orsh")
}

fn run_shell(shell: &str, script: &str) -> (i32, String) {
    let out = Command::new(shell)
        .args(["-c", script])
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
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
fn printf_strftime_and_v_array_element() {
    assert_matches_bash(
        r#"
printf '%(%Y-%m-%d %H:%M:%S)T\n' 0
printf '%(%Y)T\n' 1700000000
declare -A m
printf -v m[k] '%04d' 42
a=(x y z)
printf -v a[1] '%s!' ok
echo "${m[k]}:${a[1]}"
"#,
    );
}

#[test]
fn local_dash_saves_and_restores_shell_options() {
    assert_matches_bash(
        r#"
f() {
    local -
    set -f -u
    case $- in *f*) echo in_f;; esac
    case $- in *u*) echo in_u;; esac
}
f
case $- in *f*) echo leaked_f;; *) echo clean_f;; esac
case $- in *u*) echo leaked_u;; *) echo clean_u;; esac
"#,
    );
}

#[test]
fn shopt_full_bash52_registry_and_exit_codes() {
    assert_matches_bash(
        r#"
shopt -q patsub_replacement && echo patsub_on
shopt -q globskipdots && echo skipdots_on
shopt -s cmdhist assoc_expand_once
shopt -q assoc_expand_once && echo aeo_on
shopt -z 2>/dev/null; echo "bad_flag=$?"
shopt -s nonexistent_opt_xyz 2>/dev/null; echo "bad_name=$?"
"#,
    );
}

#[test]
fn dirstack_dirs_pushd_popd_offsets_and_no_cd() {
    assert_matches_bash(
        r#"
cd /
pushd /usr >/dev/null
pushd /tmp >/dev/null
echo "d0=$(dirs +0) d1=$(dirs +1) d2=$(dirs +2) dm0=$(dirs -0)"
pushd -n /var >/dev/null
echo "pwd=$PWD"
dirs +1
popd -n +1 >/dev/null
echo "after=$(dirs)"
"#,
    );
}

#[test]
fn mapfile_callback_and_wait_n_p() {
    assert_matches_bash(
        r#"
cb() { echo "cb:$1:$2"; }
mapfile -t -c 2 -C cb lines <<EOF
a
b
c
d
e
EOF
echo "count=${#lines[@]}:${lines[4]}"

(sleep 0.05; exit 17) & p1=$!
(sleep 0.2; exit 23) & p2=$!
wait -n -p done_pid $p1 $p2
rc1=$?
[[ $done_pid == $p1 ]] && echo "first_ok:$rc1"
wait -n -p done_pid2 $p1 $p2
rc2=$?
[[ $done_pid2 == $p2 ]] && echo "second_ok:$rc2"
"#,
    );
}
