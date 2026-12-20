//! Differential parity test suite: asserts byte-identical stdout and exact exit code
//! between `orsh` and real `/usr/bin/bash` (GNU bash 5.2) across 80+ Bash language scenarios.

use std::process::Command;

fn assert_bash_parity(name: &str, script: &str) {
    let bash_out = Command::new("/usr/bin/bash")
        .args(["--norc", "--noprofile", "-c", script])
        .output()
        .expect("run /usr/bin/bash");
    let orsh_out = Command::new(env!("CARGO_BIN_EXE_orsh"))
        .args(["--norc", "-c", script])
        .output()
        .expect("run orsh");

    let bash_code = bash_out.status.code().unwrap_or(-1);
    let orsh_code = orsh_out.status.code().unwrap_or(-1);
    let bash_stdout = String::from_utf8_lossy(&bash_out.stdout);
    let orsh_stdout = String::from_utf8_lossy(&orsh_out.stdout);

    assert_eq!(
        (orsh_code, orsh_stdout.as_ref()),
        (bash_code, bash_stdout.as_ref()),
        "\n[PARITY MISMATCH] case `{name}`\nscript:\n{script}\n--- bash stderr ---\n{}\n--- orsh stderr ---\n{}",
        String::from_utf8_lossy(&bash_out.stderr),
        String::from_utf8_lossy(&orsh_out.stderr),
    );
}

#[test]
fn parity_quoting_and_escapes() {
    let cases = [
        ("single_quote", "echo 'a $HOME \"b\" \\n'"),
        ("double_quote", "X=7; echo \"val=$X \\$X \\\"q\\\" \\\\\""),
        ("ansi_c_quote", "printf '%s' $'a\\nb\\tc\\x41\\060'"),
        ("concat_quotes", "echo 'hel'\"lo\"\\ world"),
        ("line_continuation", "echo foo\\\nbar"),
        ("hash_in_word", "echo foo#bar # comment"),
        (
            "empty_quoted_args",
            "f() { echo $#:$1:$2:$3; }; f '' \"\" x",
        ),
        ("backslash_in_dq", "echo \"\\a \\$ \\\" \\\\ \\`\""),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_brace_and_tilde_expansion() {
    let cases = [
        ("brace_list", "echo pre{a,b,c}post"),
        ("brace_cartesian", "echo {1,2}{x,y}"),
        ("brace_seq_inc", "echo {1..6}"),
        ("brace_seq_dec", "echo {5..1..2}"),
        ("brace_seq_pad", "echo {01..05}"),
        ("brace_seq_neg", "echo {-2..2}"),
        ("brace_char_seq", "echo {a..f..2}"),
        ("brace_nested", "echo {a,{b,c}}"),
        ("brace_empty_alt", "echo file{,.bak}"),
        ("brace_quoted_no_expand", "echo '{a,b}' \"{1..3}\""),
        ("tilde_home", "HOME=/tmp/myhome; echo ~/docs"),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_parameter_expansion_full_suite() {
    let cases = [
        ("default_colon_dash", "E=''; echo ${U:-d1} ${E:-d2} ${E-d3}"),
        ("default_assign", "echo ${NV:=hello} $NV"),
        (
            "default_plus",
            "X=1; E=''; echo ${X:+y} ${E:+y} ${E+y} ${U+y}",
        ),
        ("length_scalar", "S='abcdef'; echo ${#S}"),
        ("length_unicode", "S='中文ab'; echo ${#S}"),
        ("slice_pos", "S='abcdefgh'; echo ${S:2} ${S:2:3}"),
        ("slice_neg", "S='abcdefgh'; echo ${S: -3} ${S:1:-2}"),
        (
            "strip_prefix",
            "P='/usr/local/bin/orsh'; echo ${P#*/} ${P##*/}",
        ),
        (
            "strip_suffix",
            "P='/usr/local/bin/orsh'; echo ${P%/*} ${P%%/*}",
        ),
        (
            "subst_first_all",
            "S='foo bar foo'; echo ${S/foo/X} | ${S//foo/X}",
        ),
        ("subst_anchor", "S='abcabc'; echo ${S/#abc/Z} ${S/%abc/Z}"),
        (
            "case_upper_lower",
            "S='hElLo'; echo ${S^} ${S^^} ${S,} ${S,,}",
        ),
        ("indirect_var", "A=B; B=target; echo ${!A}"),
        ("prefix_names", "PX_1=a; PX_2=b; echo ${!PX_@}"),
        ("transform_u_l", "S='heLLo'; echo ${S@U} ${S@L} ${S@u}"),
        (
            "positional_at_star",
            "set -- 'a b' c; IFS=,; printf '[%s]' \"$@\"; echo; printf '[%s]' \"$*\"",
        ),
        (
            "empty_at_zero_words",
            "set --; f() { echo $#; }; f \"$@\"; f \"\"",
        ),
        (
            "embedded_at",
            "set -- x y z; f() { printf '[%s]' \"$@\"; }; f \"pre-$@-post\"",
        ),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_arrays_indexed_and_associative() {
    let cases = [
        (
            "indexed_basic",
            "a=(one two three); echo ${#a[@]} ${a[0]} ${a[2]} ${a[-1]}",
        ),
        ("indexed_sparse", "a=([2]=x [5]=y); echo ${!a[@]} : ${a[@]}"),
        ("indexed_append", "a=(1 2); a+=(3 4); echo ${a[@]}"),
        ("indexed_slice", "a=(p q r s t); echo ${a[@]:1:3}"),
        ("indexed_elem_strip", "a=(x.rs y.rs); echo ${a[@]%.rs}"),
        (
            "indexed_unset_elem",
            "a=(a b c); unset 'a[1]'; echo ${!a[@]}:${a[@]}",
        ),
        (
            "assoc_basic",
            "declare -A m; m[foo]=1; m[bar]=2; echo ${m[foo]} ${m[bar]} ${#m[@]}",
        ),
        (
            "assoc_append",
            "declare -A m; m[k]=ab; m[k]+=cd; echo ${m[k]}",
        ),
        (
            "declare_inline_arr",
            "declare -a x=(10 20 30); echo ${#x[@]} ${x[1]}",
        ),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_arithmetic_and_bitwise() {
    let cases = [
        ("arith_prec", "echo $(( 1 + 2 * 3 - 4 / 2 + 10 % 3 ))"),
        (
            "arith_pow",
            "echo $(( 2 ** 3 ** 2 )) $(( -2 ** 2 )) $(( -(2 ** 2) ))",
        ),
        (
            "arith_bases",
            "echo $(( 0xff + 010 + 2#1010 + 36#z + 64#@_ ))",
        ),
        (
            "arith_short_circuit",
            "x=0; echo $(( 0 && ++x )) $(( 1 || ++x )) $x",
        ),
        (
            "arith_ternary",
            "x=0; echo $(( 1 ? 10 : ++x )) $(( 0 ? ++x : 20 )) $x",
        ),
        (
            "arith_compound",
            "a=5; (( a += 3, a *= 2, a -= 4 )); echo $a",
        ),
        (
            "arith_inc_dec",
            "a=5; echo $(( a++ )) $(( ++a )) $(( a-- )) $(( --a )) $a",
        ),
        (
            "arith_bitwise",
            "echo $(( (1 << 5) | 3 )) $(( 255 & 15 )) $(( 6 ^ 3 )) $(( ~0 ))",
        ),
        ("arith_nested_var", "b=4; a='b+6'; echo $(( a * 2 ))"),
        (
            "arith_cmd_exit",
            "(( 0 )); e1=$?; (( 7 )); e2=$?; echo $e1 $e2",
        ),
        ("let_builtin", "let 'x=3+4' 'y=x*2'; echo $x $y"),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_control_flow_and_conditionals() {
    let cases = [
        ("if_elif_else", "for n in 1 2 3; do if [ $n -eq 1 ]; then echo A; elif [ $n -eq 2 ]; then echo B; else echo C; fi; done"),
        ("for_in_words", "for w in alpha beta gamma; do printf '%s;' $w; done"),
        ("cfor_sum", "s=0; for ((i=1; i<=20; i++)); do (( s += i )); done; echo $s"),
        ("while_break_2", "for i in 1 2; do for j in a b c; do [ $j = b ] && continue; [ $i = 2 -a $j = c ] && break 2; echo $i$j; done; done"),
        ("until_loop", "n=0; until (( n == 4 )); do (( n++ )); done; echo $n"),
        ("case_glob", "for x in foo.rs bar.py baz; do case $x in *.rs) echo rust;; *.py) echo py;; *) echo other;; esac; done"),
        ("case_fallthrough", "case ab in a*) echo 1;& b*) echo 2;;& *b) echo 3;; esac"),
        ("cond_glob_and_order", "[[ abc == a* && def != x* && abc < def && z > a ]] && echo yes"),
        ("cond_regex_rematch", "[[ ver-12.34 =~ ^([a-z]+)-([0-9]+)\\.([0-9]+)$ ]] && echo \"${BASH_REMATCH[0]}|${BASH_REMATCH[1]}|${BASH_REMATCH[2]}|${BASH_REMATCH[3]}\""),
        ("cond_nocasematch", "shopt -s nocasematch; [[ HeLLo == hello && HeLLo =~ ^hello$ ]] && echo ci"),
        ("extglob_cond", "shopt -s extglob; [[ foo == @(foo|bar) && baz == !(foo|bar) ]] && echo eg"),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}

#[test]
fn parity_functions_pipelines_redirs_and_builtins() {
    let cases = [
        ("func_recursion", "fib() { local n=$1; if (( n <= 1 )); then echo $n; return; fi; echo $(( $(fib $((n-1))) + $(fib $((n-2))) )); }; fib 7"),
        ("func_dynamic_scope", "X=g; inner() { echo $X; }; outer() { local X=l; inner; }; outer; echo $X"),
        ("pipeline_sort_uniq", "printf 'b\\na\\nb\\nc\\n' | sort | uniq | tr '\\n' ':'"),
        ("pipefail_status", "set -o pipefail; false | true; echo $? \"${PIPESTATUS[@]}\""),
        ("subshell_isolation", "X=1; ( X=2; echo $X ); echo $X"),
        ("heredoc_unquoted_and_quoted", "V=9\ncat <<EOF\na=$V\nEOF\ncat <<'EOF'\nb=$V\nEOF"),
        ("heredoc_strip_tabs", "cat <<-EOF\n\t\tindented\n\tEOF"),
        ("herestring_read", "read -r a b <<< 'hello world extra'; echo \"$a|$b\""),
        ("proc_subst", "cat <(echo proc_in_ok)"),
        ("ifs_split_colon", "IFS=:; s='a::b:c'; for x in $s; do printf '[%s]' \"$x\"; done"),
        ("printf_comprehensive", "printf '%04d|%-5s|%#x|%.2f\\n' 7 hi 26 2.5"),
        ("printf_repeat", "printf '(%s)' 1 2 3 4"),
        ("read_array_and_delim", "read -ra xs <<< '10 20 30'; echo ${#xs[@]}:${xs[2]}"),
        ("mapfile_lines", "mapfile -t ls <<< $'l1\\nl2\\nl3'; echo ${#ls[@]}:${ls[1]}"),
        ("getopts_loop", "set -- -x -y val z; out=''; while getopts ':xy:' o; do out+=\"$o=${OPTARG:-};\"; done; shift $((OPTIND-1)); echo \"$out|$1\""),
        ("set_e_cond_exempt", "set -e; if false; then echo no; fi; false || echo ok; echo done"),
        ("trap_exit", "trap 'echo at_exit' EXIT; echo body"),
        ("prefix_env_temp", "K=old; K=new sh -c 'echo $K'; echo $K"),
        ("negate_pipeline", "! false | true; echo $?; ! true | false; echo $?"),
        ("command_builtin_bypass", "echo() { builtin echo \"F:$*\"; }; echo 1; command echo 2"),
    ];
    for (n, s) in cases {
        assert_bash_parity(n, s);
    }
}
