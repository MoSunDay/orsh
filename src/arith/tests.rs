//! Unit tests and hot-path speed check for the 64-bit Bash arithmetic evaluator.

use std::time::Instant;

use crate::arith::{eval_arith, parse_bash_int};
use crate::state::ShellState;

fn st() -> ShellState {
    ShellState::from_env("orsh".into(), vec!["10".into(), "20".into()], false, false)
}

#[test]
fn basic_precedence_and_parens() {
    let mut s = st();
    assert_eq!(eval_arith("1 + 2 * 3", &mut s).unwrap(), 7);
    assert_eq!(eval_arith("(1 + 2) * 3", &mut s).unwrap(), 9);
    assert_eq!(eval_arith("20 / 3", &mut s).unwrap(), 6);
    assert_eq!(eval_arith("20 % 3", &mut s).unwrap(), 2);
}

#[test]
fn power_right_associative_and_unary_precedence() {
    let mut s = st();
    assert_eq!(eval_arith("2 ** 3 ** 2", &mut s).unwrap(), 512);
    assert_eq!(eval_arith("-2 ** 2", &mut s).unwrap(), 4);
    assert_eq!(eval_arith("-(2 ** 2)", &mut s).unwrap(), -4);
    assert!(eval_arith("2 ** -1", &mut s).is_err());
}

#[test]
fn bases_hex_octal_and_base64() {
    assert_eq!(parse_bash_int("0xff").unwrap(), 255);
    assert_eq!(parse_bash_int("0X10").unwrap(), 16);
    assert_eq!(parse_bash_int("077").unwrap(), 63);
    assert_eq!(parse_bash_int("2#10110").unwrap(), 22);
    assert_eq!(parse_bash_int("36#z").unwrap(), 35);
    assert_eq!(parse_bash_int("64#@_").unwrap(), 4031);
    assert!(parse_bash_int("2#2").is_err());
    assert!(parse_bash_int("65#1").is_err());
}

#[test]
fn short_circuit_logical_and_ternary_skip_side_effects() {
    let mut s = st();
    assert_eq!(eval_arith("x=0, 0 && ++x", &mut s).unwrap(), 0);
    assert_eq!(s.get_int_fast("x"), Some(0));
    assert_eq!(eval_arith("1 || ++x", &mut s).unwrap(), 1);
    assert_eq!(s.get_int_fast("x"), Some(0));
    assert_eq!(eval_arith("0 && (1 / 0)", &mut s).unwrap(), 0);
    assert_eq!(eval_arith("1 ? 42 : ++x", &mut s).unwrap(), 42);
    assert_eq!(s.get_int_fast("x"), Some(0));
    assert_eq!(eval_arith("0 ? ++x : 99", &mut s).unwrap(), 99);
    assert_eq!(s.get_int_fast("x"), Some(0));
}

#[test]
fn compound_assignments_and_inc_dec() {
    let mut s = st();
    assert_eq!(eval_arith("a = 10", &mut s).unwrap(), 10);
    assert_eq!(eval_arith("a += 5", &mut s).unwrap(), 15);
    assert_eq!(eval_arith("a -= 3", &mut s).unwrap(), 12);
    assert_eq!(eval_arith("a *= 2", &mut s).unwrap(), 24);
    assert_eq!(eval_arith("a /= 4", &mut s).unwrap(), 6);
    assert_eq!(eval_arith("a %= 4", &mut s).unwrap(), 2);
    assert_eq!(eval_arith("a <<= 3", &mut s).unwrap(), 16);
    assert_eq!(eval_arith("a >>= 1", &mut s).unwrap(), 8);
    assert_eq!(eval_arith("a |= 3", &mut s).unwrap(), 11);
    assert_eq!(eval_arith("a &= 6", &mut s).unwrap(), 2);
    assert_eq!(eval_arith("a ^= 7", &mut s).unwrap(), 5);
    assert_eq!(eval_arith("a++", &mut s).unwrap(), 5);
    assert_eq!(eval_arith("++a", &mut s).unwrap(), 7);
    assert_eq!(eval_arith("a--", &mut s).unwrap(), 7);
    assert_eq!(eval_arith("--a", &mut s).unwrap(), 5);
}

#[test]
fn bitwise_and_comparison_operators() {
    let mut s = st();
    assert_eq!(eval_arith("~0", &mut s).unwrap(), -1);
    assert_eq!(eval_arith("!0", &mut s).unwrap(), 1);
    assert_eq!(eval_arith("!5", &mut s).unwrap(), 0);
    assert_eq!(eval_arith("1 << 4", &mut s).unwrap(), 16);
    assert_eq!(eval_arith("32 >> 2", &mut s).unwrap(), 8);
    assert_eq!(eval_arith("(5 & 3) | (4 ^ 1)", &mut s).unwrap(), 5);
    assert_eq!(
        eval_arith("3 < 4 && 4 <= 4 && 5 > 4 && 5 >= 5", &mut s).unwrap(),
        1
    );
    assert_eq!(eval_arith("3 == 3 && 3 != 4", &mut s).unwrap(), 1);
}

#[test]
fn nested_var_expressions_and_dollar_vars() {
    let mut s = st();
    s.set_var("b", "7".into()).unwrap();
    s.set_var("a", "b + 3".into()).unwrap();
    assert_eq!(eval_arith("a * 2", &mut s).unwrap(), 20);
    assert_eq!(eval_arith("$1 + $2", &mut s).unwrap(), 30);
    assert_eq!(eval_arith("unset_var + 5", &mut s).unwrap(), 5);
}

#[test]
fn array_element_arithmetic_read_and_write() {
    let mut s = st();
    eval_arith("arr[0] = 10, arr[1] = arr[0] * 3, arr[1] += 5", &mut s).unwrap();
    assert_eq!(eval_arith("arr[1]", &mut s).unwrap(), 35);
    assert_eq!(eval_arith("++arr[1]", &mut s).unwrap(), 36);
}

#[test]
fn division_by_zero_and_syntax_errors() {
    let mut s = st();
    assert!(eval_arith("10 / 0", &mut s).is_err());
    assert!(eval_arith("10 % 0", &mut s).is_err());
    assert!(eval_arith("(1 + 2", &mut s).is_err());
    assert!(eval_arith("1 +", &mut s).is_err());
    assert_eq!(eval_arith("   ", &mut s).unwrap(), 0);
}

#[test]
fn nounset_errors_on_missing_var() {
    let mut s = st();
    s.options.nounset = true;
    assert!(eval_arith("no_such_var + 1", &mut s).is_err());
}

#[test]
fn comma_operator_and_right_assoc_assign() {
    let mut s = st();
    assert_eq!(eval_arith("a = b = 9, a + b", &mut s).unwrap(), 18);
}

#[test]
fn bench_20k_evals_runs_fast() {
    let mut s = st();
    s.set_int_fast("sum", 0).unwrap();
    s.set_int_fast("i", 0).unwrap();
    let toks = crate::arith::lex_arith("sum += i, i++").unwrap();
    let t0 = Instant::now();
    for _ in 0..20_000 {
        crate::arith::eval::eval_tokens(&toks, &mut s, 0).unwrap();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("arith_20k_eval_ms={ms:.3}");
    assert_eq!(s.get_int_fast("sum"), Some(199_990_000));
    assert!(ms < 500.0, "20k arith evals took too long: {ms:.2}ms");
}

#[test]
fn unary_plus_minus_and_double_negation() {
    let mut s = st();
    assert_eq!(eval_arith("+42", &mut s).unwrap(), 42);
    assert!(eval_arith("--5", &mut s).is_err());
    assert_eq!(eval_arith("-(-5)", &mut s).unwrap(), 5);
    assert_eq!(eval_arith("!!7", &mut s).unwrap(), 1);
}

#[test]
fn wrapping_64bit_overflow_matches_bash() {
    let mut s = st();
    assert_eq!(
        eval_arith("9223372036854775807 + 1", &mut s).unwrap(),
        i64::MIN
    );
}

#[test]
fn nested_ternary_right_associative() {
    let mut s = st();
    assert_eq!(eval_arith("0 ? 1 : 0 ? 2 : 3", &mut s).unwrap(), 3);
    assert_eq!(eval_arith("0 ? 1 : 1 ? 2 : 3", &mut s).unwrap(), 2);
}

#[test]
fn octal_zero_and_negative_division() {
    let mut s = st();
    assert_eq!(eval_arith("0", &mut s).unwrap(), 0);
    assert_eq!(eval_arith("-7 / 2", &mut s).unwrap(), -3);
    assert_eq!(eval_arith("-7 % 2", &mut s).unwrap(), -1);
}

#[test]
fn special_dollar_params_in_arith() {
    let mut s = st();
    s.last_status = 3;
    assert_eq!(eval_arith("$? + $#", &mut s).unwrap(), 5);
}

#[test]
fn readonly_var_write_fails_in_arith() {
    let mut s = st();
    s.scopes
        .declare_var(
            "RO",
            Some(crate::state::var::VarValue::IntFast(5)),
            crate::state::var::VarAttrs::from_bits(crate::state::var::VarAttrs::READONLY),
            crate::state::var::VarAttrs::empty(),
            true,
        )
        .unwrap();
    assert!(eval_arith("RO = 6", &mut s).is_err());
    assert!(eval_arith("++RO", &mut s).is_err());
}

#[test]
fn recursion_guard_prevents_stack_overflow() {
    let mut s = st();
    s.set_var("a", "b".into()).unwrap();
    s.set_var("b", "a".into()).unwrap();
    assert!(eval_arith("a", &mut s).is_err());
}

#[test]
fn empty_string_var_evaluates_to_zero() {
    let mut s = st();
    s.set_var("e", "".into()).unwrap();
    assert_eq!(eval_arith("e + 9", &mut s).unwrap(), 9);
}
