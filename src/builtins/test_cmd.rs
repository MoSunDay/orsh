//! POSIX/Bash `test` and `[` builtin expression evaluator.

use std::io::Write;

use crate::exec::cond_eval::{eval_file_cmp, eval_unary_test};
use crate::exec::ExecFlow;
use crate::state::ShellState;

pub fn cmd_test(is_bracket: bool, args: &[String], state: &ShellState) -> ExecFlow {
    let slice = if is_bracket {
        if args.last().map(String::as_str) != Some("]") {
            let _ = writeln!(std::io::stderr(), "orsh: [: missing `]`");
            return ExecFlow::Normal(2);
        }
        &args[..args.len() - 1]
    } else {
        args
    };

    match eval_test_args(slice, state) {
        Ok(true) => ExecFlow::Normal(0),
        Ok(false) => ExecFlow::Normal(1),
        Err(msg) => {
            let _ = writeln!(std::io::stderr(), "orsh: test: {msg}");
            ExecFlow::Normal(2)
        }
    }
}

fn eval_test_args(args: &[String], state: &ShellState) -> Result<bool, String> {
    // POSIX exact 0/1/2/3/4-argument disambiguation rules before general parser.
    match args.len() {
        0 => return Ok(false),
        1 => return Ok(!args[0].is_empty()),
        2 => {
            if args[0] == "!" {
                return Ok(args[1].is_empty());
            }
            if is_test_unary(&args[0]) {
                return eval_unary_test(&args[0], &args[1], state);
            }
        }
        3 => {
            if is_test_binary(&args[1]) {
                return eval_binary(&args[0], &args[1], &args[2]);
            }
            if args[0] == "!" {
                return Ok(!eval_test_args(&args[1..], state)?);
            }
            if args[0] == "(" && args[2] == ")" {
                return Ok(!args[1].is_empty());
            }
        }
        4 => {
            if args[0] == "!" {
                return Ok(!eval_test_args(&args[1..], state)?);
            }
            if args[0] == "(" && args[3] == ")" {
                return eval_test_args(&args[1..3], state);
            }
        }
        _ => {}
    }

    let mut p = TestParser {
        args,
        pos: 0,
        state,
    };
    let res = p.parse_or()?;
    if p.pos < args.len() {
        return Err(format!("too many arguments near `{}`", args[p.pos]));
    }
    Ok(res)
}

struct TestParser<'a> {
    args: &'a [String],
    pos: usize,
    state: &'a ShellState,
}

impl<'a> TestParser<'a> {
    fn peek(&self) -> Option<&str> {
        self.args.get(self.pos).map(String::as_str)
    }

    fn peek_at(&self, off: usize) -> Option<&str> {
        self.args.get(self.pos + off).map(String::as_str)
    }

    fn parse_or(&mut self) -> Result<bool, String> {
        let mut lhs = self.parse_and()?;
        while self.peek() == Some("-o") {
            self.pos += 1;
            let rhs = self.parse_and()?;
            lhs = lhs || rhs;
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<bool, String> {
        let mut lhs = self.parse_not()?;
        while self.peek() == Some("-a") {
            self.pos += 1;
            let rhs = self.parse_not()?;
            lhs = lhs && rhs;
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> Result<bool, String> {
        if self.peek() == Some("!") {
            self.pos += 1;
            return Ok(!self.parse_not()?);
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<bool, String> {
        let Some(tok) = self.peek().map(str::to_owned) else {
            return Err("expected operand".to_owned());
        };
        if tok == "(" {
            self.pos += 1;
            let val = self.parse_or()?;
            if self.peek() != Some(")") {
                return Err("expected `)`".to_owned());
            }
            self.pos += 1;
            return Ok(val);
        }
        // Binary operator takes precedence over unary when `tok op rhs` has valid binary op.
        if let (Some(op), Some(rhs)) = (self.peek_at(1), self.peek_at(2)) {
            if is_test_binary(op) {
                let op = op.to_owned();
                let rhs = rhs.to_owned();
                self.pos += 3;
                return eval_binary(&tok, &op, &rhs);
            }
        }
        if is_test_unary(&tok) {
            if let Some(arg) = self.peek_at(1).map(str::to_owned) {
                self.pos += 2;
                return eval_unary_test(&tok, &arg, self.state);
            }
        }
        self.pos += 1;
        Ok(!tok.is_empty())
    }
}

fn eval_binary(lhs: &str, op: &str, rhs: &str) -> Result<bool, String> {
    match op {
        "=" | "==" => Ok(lhs == rhs),
        "!=" => Ok(lhs != rhs),
        "<" => Ok(lhs < rhs),
        ">" => Ok(lhs > rhs),
        "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
            let a = lhs
                .trim()
                .parse::<i64>()
                .map_err(|_| format!("{lhs}: integer expression expected"))?;
            let b = rhs
                .trim()
                .parse::<i64>()
                .map_err(|_| format!("{rhs}: integer expression expected"))?;
            Ok(match op {
                "-eq" => a == b,
                "-ne" => a != b,
                "-lt" => a < b,
                "-le" => a <= b,
                "-gt" => a > b,
                "-ge" => a >= b,
                _ => unreachable!(),
            })
        }
        "-ef" | "-nt" | "-ot" => Ok(eval_file_cmp(op, lhs, rhs)),
        _ => Err(format!("unknown binary operator: {op}")),
    }
}

fn is_test_unary(s: &str) -> bool {
    matches!(
        s,
        "-a" | "-b"
            | "-c"
            | "-d"
            | "-e"
            | "-f"
            | "-g"
            | "-h"
            | "-k"
            | "-n"
            | "-o"
            | "-p"
            | "-r"
            | "-s"
            | "-t"
            | "-u"
            | "-v"
            | "-w"
            | "-x"
            | "-z"
            | "-G"
            | "-L"
            | "-N"
            | "-O"
            | "-R"
            | "-S"
    )
}

fn is_test_binary(s: &str) -> bool {
    matches!(
        s,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-ef"
            | "-nt"
            | "-ot"
    )
}
