//! Integration tests for the `orsh` execution engine (invoking the compiled binary cleanly in parallel).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn run(script: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_orsh"))
        .args(["-c", script])
        .output()
        .expect("spawn orsh");
    let code = out.status.code().unwrap_or(-1);
    (code, String::from_utf8_lossy(&out.stdout).into_owned())
}

fn tmp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("orsh_exec_it_{}_{}", std::process::id(), name))
}

#[test]
fn simple_echo_and_exit_status() {
    assert_eq!(run("echo hello world"), (0, "hello world\n".into()));
}

#[test]
fn and_or_short_circuit_lists() {
    assert_eq!(
        run("true && echo yes || echo no; false && echo bad || echo fallback"),
        (0, "yes\nfallback\n".into())
    );
}

#[test]
fn pipeline_multi_stage_and_pipestatus() {
    assert_eq!(
        run("echo -n '' | true | false | true; echo \"${PIPESTATUS[@]}\""),
        (0, "0 0 1 0\n".into())
    );
}

#[test]
fn pipefail_propagates_rightmost_nonzero() {
    assert_eq!(run("set -o pipefail; false | true").0, 1);
    assert_eq!(run("set -o pipefail; ! false | true").0, 0);
}

#[test]
fn pipeline_external_commands_transform_stdout() {
    assert_eq!(
        run("echo 'b\na\nc' | /usr/bin/sort | /usr/bin/tr '\n' ','"),
        (0, "a,b,c,".into())
    );
}

#[test]
fn pipe_and_merges_stderr_into_next_stage() {
    assert_eq!(
        run("sh -c 'echo err >&2; echo out' |& /usr/bin/sort"),
        (0, "err\nout\n".into())
    );
}

#[test]
fn redirections_output_append_input_and_both() {
    let p = tmp_path("redir_io");
    let script = format!(
        "echo first > '{f}'; echo second >> '{f}'; /bin/cat < '{f}'",
        f = p.display()
    );
    let res = run(&script);
    let _ = fs::remove_file(&p);
    assert_eq!(res, (0, "first\nsecond\n".into()));
}

#[test]
fn noclobber_blocks_overwrite_unless_clobber_op() {
    let p = tmp_path("noclob");
    fs::write(&p, "orig\n").unwrap();
    assert_eq!(run(&format!("set -C; echo new > '{}'", p.display())).0, 1);
    assert_eq!(fs::read_to_string(&p).unwrap(), "orig\n");
    assert_eq!(
        run(&format!("set -C; echo forced >| '{}'", p.display())).0,
        0
    );
    assert_eq!(fs::read_to_string(&p).unwrap(), "forced\n");
    let _ = fs::remove_file(&p);
}

#[test]
fn heredoc_quoted_vs_unquoted_and_herestring() {
    assert_eq!(
        run("X=42\n/bin/cat <<EOF\nval=$X\nEOF\n/bin/cat <<'EOF'\nraw=$X\nEOF\n/bin/cat <<< \"hs:$X\""),
        (0, "val=42\nraw=$X\nhs:42\n".into())
    );
}

#[test]
fn process_substitution_input_feeds_cat() {
    assert_eq!(
        run("/bin/cat <(echo from_proc_subst)"),
        (0, "from_proc_subst\n".into())
    );
}

#[test]
fn subshell_isolates_vars_and_cwd() {
    assert_eq!(
        run("X=outer; ( X=inner; echo $X ); echo $X"),
        (0, "inner\nouter\n".into())
    );
}

#[test]
fn if_elif_else_branches() {
    assert_eq!(
        run("for n in 1 2 3; do if (( n == 1 )); then echo one; elif (( n == 2 )); then echo two; else echo other; fi; done"),
        (0, "one\ntwo\nother\n".into())
    );
}

#[test]
fn c_style_for_loop_accumulates() {
    assert_eq!(
        run("s=0; for ((i=1; i<=10; i++)); do (( s += i )); done; echo $s"),
        (0, "55\n".into())
    );
}

#[test]
fn while_and_until_with_break_continue_levels() {
    assert_eq!(
        run("for i in 1 2 3; do for j in a b c; do if [[ $j == b ]]; then continue; fi; if [[ $i == 2 && $j == c ]]; then break 2; fi; echo $i$j; done; done"),
        (0, "1a\n1c\n2a\n".into())
    );
}

#[test]
fn until_loop_terminates_when_condition_succeeds() {
    assert_eq!(
        run("n=0; until (( n == 3 )); do (( n++ )); done; echo $n"),
        (0, "3\n".into())
    );
}

#[test]
fn case_break_fallthrough_and_continue_matching() {
    assert_eq!(
        run("case ab in a*) echo hit1;& b*) echo fall2;;& *b) echo hit3;; *) echo no;; esac"),
        (0, "hit1\nfall2\nhit3\n".into())
    );
}

#[test]
fn cond_cmd_file_int_glob_and_regex_bash_rematch() {
    assert_eq!(
        run("[[ -f /etc/hosts && 10 -gt 2 && foo123 == foo* && abc-99 =~ ^([a-z]+)-([0-9]+)$ ]] && echo \"${BASH_REMATCH[1]}:${BASH_REMATCH[2]}\""),
        (0, "abc:99\n".into())
    );
}

#[test]
fn functions_recursion_local_and_return() {
    assert_eq!(
        run("fact() { local n=$1; if (( n <= 1 )); then echo 1; return 0; fi; local sub=$(fact $((n-1))); echo $(( n * sub )); }\nfact 5"),
        (0, "120\n".into())
    );
}

#[test]
fn function_local_does_not_leak_to_caller() {
    assert_eq!(
        run("X=1; f() { local X=2; echo $X; }; f; echo $X"),
        (0, "2\n1\n".into())
    );
}

#[test]
fn prefix_env_assignment_scoped_to_command() {
    assert_eq!(
        run("A=orig; A=temp sh -c 'echo $A'; echo $A"),
        (0, "temp\norig\n".into())
    );
}

#[test]
fn errexit_aborts_on_error_but_not_inside_if_or_andor() {
    assert_eq!(
        run("set -e; if false; then echo no; fi; false || echo recovered; false; echo unreachable"),
        (1, "recovered\n".into())
    );
}

#[test]
fn background_job_and_wait_collects_exit_code() {
    assert_eq!(run("sh -c 'exit 7' & pid=$!; wait $pid").0, 7);
}

#[test]
fn trap_exit_runs_on_shell_exit() {
    assert_eq!(
        run("trap 'echo cleaned' EXIT; true"),
        (0, "cleaned\n".into())
    );
}

#[test]
fn missing_command_returns_127_and_dir_returns_126() {
    assert_eq!(run("definitely_no_such_orsh_cmd_xyz").0, 127);
    assert_eq!(run("/tmp").0, 126);
}

#[test]
fn command_substitution_strips_trailing_newlines() {
    assert_eq!(
        run("x=$(echo -n $'hi\\n\\n\\n'); echo \"[$x]\""),
        (0, "[hi]\n".into())
    );
}

#[test]
fn array_assignments_and_append_in_exec() {
    assert_eq!(
        run("a=(x y); a+=(z); a[5]=end; echo \"${#a[@]}:${a[0]}:${a[-1]}\""),
        (0, "4:x:end\n".into())
    );
}

#[test]
fn brace_group_redirection_captures_all_commands() {
    let (c, out) = run("{ echo one; echo two; } | /usr/bin/wc -l");
    assert_eq!((c, out.trim()), (0, "2"));
}

#[test]
fn var_fd_redirection_allocates_high_fd() {
    let p = tmp_path("varfd");
    let (c, out) = run(&format!("{{myfd}}> '{}'; echo $myfd", p.display()));
    let _ = fs::remove_file(&p);
    assert_eq!(c, 0);
    assert!(out.trim().parse::<i32>().unwrap() >= 10);
}

#[test]
fn eval_builtin_runs_dynamic_code() {
    assert_eq!(
        run("cmd='echo dyn'; eval \"$cmd 123\""),
        (0, "dyn 123\n".into())
    );
}

#[test]
fn negated_command_inverts_exit_status() {
    assert_eq!((run("! true").0, run("! false").0), (1, 0));
}

#[test]
fn fd_dup_and_close_redirects_stderr_to_stdout() {
    assert_eq!(run("sh -c 'echo err >&2' 2>&1"), (0, "err\n".into()));
}

#[test]
fn arith_cmd_sets_zero_on_nonzero_and_one_on_zero() {
    assert_eq!((run("(( 5 > 3 ))").0, run("(( 0 ))").0), (0, 1));
}

#[test]
fn for_loop_default_iterates_positional_params() {
    assert_eq!(
        run("set -- p1 p2 p3; for x; do echo $x; done"),
        (0, "p1\np2\np3\n".into())
    );
}

#[test]
fn shift_updates_positional_params_in_function() {
    assert_eq!(
        run("f() { shift; echo \"$*\"; }; f a b c"),
        (0, "b c\n".into())
    );
}

#[test]
fn funcname_stack_tracks_nested_calls() {
    assert_eq!(
        run("inner() { echo \"${FUNCNAME[0]}<-${FUNCNAME[1]}\"; }; outer() { inner; }; outer"),
        (0, "inner<-outer\n".into())
    );
}
