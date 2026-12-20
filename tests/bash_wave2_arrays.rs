//! Wave 2 regression tests for array `[k]+=v` compound literals, integer-attribute arrays
//! (`appendop.tests`), associative array arithmetic `(( assoc[$key]++ ))`, `[[ -v arr[k] ]]`,
//! `[[ -R ref ]]`, `declare -n` filtering, and `readonly a=(1)` inside functions.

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
fn integer_attribute_scalar_and_array_append_and_keyed_plus_eq() {
    assert_matches_bash(
        r#"
b=4+1
typeset -i b
b+=37
echo "$b"

unset x
x=(1 2 3 4 5)
typeset -i x
x[4]+=7
echo "${x[@]}"
x=(1 2 3 4 [4]=7+11)
echo "${x[@]}"
x=(1 2 [2]+=7 4 5)
echo "${x[@]}"
x+=([3]+=9 [5]=9)
echo "${x[@]}"
readonly x+=0
"#,
    );
}

#[test]
fn assoc_array_arithmetic_special_keys_and_no_code_injection() {
    assert_matches_bash(
        r#"
declare -A assoc
key='x],b[$(echo INJECTED)]'
(( assoc[$key]++ ))
(( assoc['$key']++ ))
(( assoc["$key"]++ ))
echo "k1=${assoc[$key]} k2=${assoc['$key']}"

declare -A a
b="80's"
(( ++a[$b] ))
(( a[$b] += 4 ))
echo "b=${a[$b]}"
"#,
    );
}

#[test]
fn cond_test_v_array_elements_and_r_nameref_and_declare_filter() {
    assert_matches_bash(
        r#"
declare -A m=([foo]=1 [@]=at)
[[ -v m[foo] ]] && echo v_assoc_ok
[[ -v m[missing] ]] || echo v_assoc_miss
[[ -v m[@] ]] && echo v_assoc_at
a=(10 20)
[[ -v a[1] ]] && echo v_idx_ok
[[ -v a[5] ]] || echo v_idx_miss
[[ -v a[@] ]] && echo v_idx_all

target=hello
declare -n ref=target
[[ -R ref ]] && echo r_is_ref
[[ -R target ]] || echo r_not_ref
declare -n | grep 'ref='
"#,
    );
}

#[test]
fn readonly_inline_array_inside_function_sets_value_before_locking() {
    assert_matches_bash(
        r#"
a=(outside)
f1() { readonly a=(1); }
f1
declare -p a
"#,
    );
}
