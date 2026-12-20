//! Wave 2 regression tests for Bash 5.2/5.3 dynamic variables (`EPOCHSECONDS`, `EPOCHREALTIME`,
//! `SRANDOM`, `BASH_VERSINFO`, `BASH_ARGV0`, `BASH_COMMAND`, `DIRSTACK`, `BASH_SOURCE`,
//! `BASH_LINENO`), `${var@E/@P/@K/@k}`, `patsub_replacement`, quote-aware tilde & `nquote`.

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
fn dynamic_vars_epoch_srandom_argv0_versinfo_dirstack() {
    let (rc, out) = run_shell(
        orsh_bin(),
        r#"
[[ $EPOCHSECONDS =~ ^[0-9]{10,}$ ]] && echo epoch_s_ok
[[ $EPOCHREALTIME =~ ^[0-9]{10,}\.[0-9]{6}$ ]] && echo epoch_rt_ok
r1=$SRANDOM; r2=$SRANDOM
[[ $r1 =~ ^[0-9]+$ && $r2 =~ ^[0-9]+$ && $r1 != $r2 ]] && echo srandom_ok
echo "v=${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]}"
BASH_ARGV0=custom0
echo "0=$0 argv0=$BASH_ARGV0"
echo "cmd=$BASH_COMMAND"
cd /tmp
pushd /usr >/dev/null
echo "ds=${#DIRSTACK[@]}:${DIRSTACK[0]}:${DIRSTACK[1]}:~0=$(echo ~0):~1=$(echo ~1)"
"#,
    );
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        "epoch_s_ok\nepoch_rt_ok\nsrandom_ok\nv=5.2\n0=custom0 argv0=custom0\ncmd=echo \"cmd=$BASH_COMMAND\"\nds=2:/usr:/tmp:~0=/usr:~1=/tmp\n"
    );
}

#[test]
fn transform_operators_e_p_k_big_k() {
    assert_matches_bash(
        r#"
s='a\tb\nc'
printf '<%s>\n' "${s@E}"
p='\u:\$'
[[ "${p@P}" == *":$" ]] && echo p_ok
foo=( 'zero z' 'one o' )
echo "${foo[@]@K}"
printf '<%s> ' "${foo[@]@k}"; echo
"#,
    );
}

#[test]
fn patsub_replacement_unescaped_and_escaped_ampersand() {
    assert_matches_bash(
        r#"
x=hello
echo "${x/ell/[&]}"
echo "${x/ell/[\&]}"
echo "${x/ell/'&'}"
r='(&)'
echo "${x/ell/$r}"
echo "${x/ell/"$r"}"
shopt -u patsub_replacement
echo "${x/ell/[&]}"
"#,
    );
}

#[test]
fn quote_aware_tilde_and_nquote_extquote_backslash() {
    assert_matches_bash(
        r#"
set +o posix
HOME=/usr/xyz
XPATH=/bin:/usr/bin:.
PPATH=$XPATH:~/bin; echo "$PPATH"
PPATH="$XPATH:~/bin"; echo "$PPATH"
export PPATH=$XPATH:~/bin; echo "$PPATH"
export PPATH="$XPATH:~/bin"; echo "$PPATH"
case ~ in $HOME) echo c1;; esac
case ~ in ~) echo c2;; esac
printf '%q\n' '~'
unset mytab
printf '<%s>\n' "${mytab:-$'\t'}"
x='\a'
printf '<%s>\n' $x
"#,
    );
}
