//! Multi-line real-world Bash script execution parity tests (including local `ag-tmux.sh`).

use std::fs;
use std::process::Command;

fn run_both_script(name: &str, script_content: &str, args: &[&str]) {
    let path = std::env::temp_dir().join(format!("orsh_script_{}_{}.sh", std::process::id(), name));
    fs::write(&path, script_content).expect("write script");

    let bash_out = Command::new("/usr/bin/bash")
        .args(["--norc", "--noprofile"])
        .arg(&path)
        .args(args)
        .output()
        .expect("run bash");
    let orsh_out = Command::new(env!("CARGO_BIN_EXE_orsh"))
        .arg("--norc")
        .arg(&path)
        .args(args)
        .output()
        .expect("run orsh");

    let _ = fs::remove_file(&path);

    assert_eq!(
        (
            orsh_out.status.code(),
            String::from_utf8_lossy(&orsh_out.stdout).as_ref()
        ),
        (
            bash_out.status.code(),
            String::from_utf8_lossy(&bash_out.stdout).as_ref()
        ),
        "script `{name}` mismatch\nbash stderr: {}\norsh stderr: {}",
        String::from_utf8_lossy(&bash_out.stderr),
        String::from_utf8_lossy(&orsh_out.stderr),
    );
}

#[test]
fn script_cli_argument_parser_and_arrays() {
    let script = r#"#!/usr/bin/env bash
set -euo pipefail

mode="default"
items=()
while getopts ":m:v" opt; do
  case "$opt" in
    m) mode="$OPTARG" ;;
    v) mode="${mode}+verbose" ;;
    *) echo "bad:$OPTARG"; exit 2 ;;
  esac
done
shift $((OPTIND - 1))
for arg in "$@"; do
  items+=("[$arg]")
done
printf 'mode=%s count=%d items=%s\n' "$mode" "${#items[@]}" "${items[*]}"
"#;
    run_both_script(
        "cli_parser",
        script,
        &["-m", "fast", "-v", "one", "two words"],
    );
}

#[test]
fn script_kv_config_parser_with_regex_and_assoc_array() {
    let script = r#"#!/usr/bin/env bash
set -euo pipefail

declare -A cfg
while IFS= read -r line; do
  [[ -z "$line" || "$line" == \#* ]] && continue
  if [[ "$line" =~ ^([a-zA-Z_][a-zA-Z0-9_]*)=(.*)$ ]]; then
    cfg["${BASH_REMATCH[1]}"]="${BASH_REMATCH[2]}"
  fi
done <<'EOF'
# sample config
host=node03.lan
port=9001
model=Qwen4-35B
EOF

printf '%s:%s/%s\n' "${cfg[host]}" "${cfg[port]}" "${cfg[model]}"
"#;
    run_both_script("kv_parser", script, &[]);
}

#[test]
fn script_pipeline_word_frequency_and_functions() {
    let script = r#"#!/usr/bin/env bash
normalize() {
  local s="$1"
  s="${s,,}"
  s="${s//[^a-z]/}"
  printf '%s\n' "$s"
}

for w in "Hello!" "WORLD?" "hello." "Rust123" "world"; do
  normalize "$w"
done | sort | uniq -c | awk '{print $2 ":" $1}'
"#;
    run_both_script("word_freq", script, &[]);
}

#[test]
fn script_nested_traps_subshells_and_exit_codes() {
    let script = r#"#!/usr/bin/env bash
log=""
trap 'echo "FINAL:$log"' EXIT
step() {
  log+="$1,"
  return "$2"
}
step a 0 && step b 0
step c 3 || step d 0
(
  trap 'echo SUB_EXIT' EXIT
  echo "in_sub:$log"
)
echo "after_sub:$log"
"#;
    run_both_script("traps_subshells", script, &[]);
}

#[test]
fn script_c_for_prime_sieve_and_arrays() {
    let script = r#"#!/usr/bin/env bash
limit=30
primes=()
for ((n=2; n<=limit; n++)); do
  is_prime=1
  for ((d=2; d*d<=n; d++)); do
    if (( n % d == 0 )); then
      is_prime=0
      break
    fi
  done
  (( is_prime )) && primes+=("$n")
done
echo "${primes[*]}"
"#;
    run_both_script("primes", script, &[]);
}

#[test]
fn script_loads_and_invokes_real_local_ag_tmux_helpers() {
    let ag_path = "/home/m/.local/lib/antigravity/ag-tmux.sh";
    if !std::path::Path::new(ag_path).exists() {
        return;
    }
    let script = format!(
        r#"#!/usr/bin/env bash
source "{ag_path}"
type -t ag al ad ar ac | tr '\n' ' '
echo
printf 't=%s name=%s\n' "$(_ag_t demo)" "$(cd /tmp && _ag_session_name)"
"#
    );
    run_both_script("local_ag_tmux", &script, &[]);
}
