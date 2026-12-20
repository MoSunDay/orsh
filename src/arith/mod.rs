//! Fast 64-bit Bash-aligned arithmetic tokenizer and public API.

pub mod assoc;
pub mod eval;
pub mod ops;
#[cfg(test)]
mod tests;

use crate::state::ShellState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ArithTok {
    Num(i64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    StarStar,
    PlusPlus,
    MinusMinus,
    Bang,
    Tilde,
    Amp,
    Pipe,
    Caret,
    AmpAmp,
    PipePipe,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Shl,
    Shr,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    ShlEq,
    ShrEq,
    AmpEq,
    CaretEq,
    PipeEq,
    Question,
    Colon,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Eof,
}

/// Evaluates a Bash 64-bit integer arithmetic expression against `state`.
pub fn eval_arith(expr: &str, state: &mut ShellState) -> Result<i64, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let tokens = lex_arith(trimmed)?;
    eval::eval_tokens(&tokens, state, 0)
}

/// Parses a Bash integer literal: decimal, `0x` hex, `0` octal, or `base#digits` (2..=64).
pub fn parse_bash_int(raw: &str) -> Result<i64, String> {
    if let Some((base_s, digits)) = raw.split_once('#') {
        let base: u64 = base_s
            .parse()
            .map_err(|_| format!("invalid arithmetic base: {raw}"))?;
        if !(2..=64).contains(&base) || digits.is_empty() {
            return Err(format!("invalid arithmetic base: {raw}"));
        }
        let mut acc: u64 = 0;
        for b in digits.bytes() {
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u64,
                b'a'..=b'z' => (b - b'a') as u64 + 10,
                b'A'..=b'Z' => {
                    if base <= 36 {
                        (b - b'A') as u64 + 10
                    } else {
                        (b - b'A') as u64 + 36
                    }
                }
                b'@' => 62,
                b'_' => 63,
                _ => return Err(format!("invalid digit in {raw}")),
            };
            if d >= base {
                return Err(format!("value too great for base: {raw}"));
            }
            acc = acc.wrapping_mul(base).wrapping_add(d);
        }
        return Ok(acc as i64);
    }
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16)
            .map(|v| v as i64)
            .map_err(|_| format!("invalid hex number: {raw}"));
    }
    if raw.starts_with('0') && raw.len() > 1 {
        return u64::from_str_radix(&raw[1..], 8)
            .map(|v| v as i64)
            .map_err(|_| format!("invalid octal number: {raw}"));
    }
    raw.parse::<i64>()
        .map_err(|_| format!("invalid integer constant: {raw}"))
}

pub(crate) fn lex_arith(src: &str) -> Result<Vec<ArithTok>, String> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::with_capacity(src.len() / 2 + 2);

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'#'
                    || bytes[i] == b'@'
                    || bytes[i] == b'_')
            {
                i += 1;
            }
            let num = parse_bash_int(&src[start..i])?;
            out.push(ArithTok::Num(num));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(ArithTok::Ident(src[start..i].to_owned()));
            continue;
        }
        if b == b'$' {
            i += 1;
            let start = i;
            if i < bytes.len() && matches!(bytes[i], b'?' | b'$' | b'!' | b'#' | b'0'..=b'9') {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i == start {
                    i += 1;
                }
                out.push(ArithTok::Ident(src[start..i].to_owned()));
                continue;
            }
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i == start {
                return Err("arithmetic syntax error near `$`".to_owned());
            }
            out.push(ArithTok::Ident(src[start..i].to_owned()));
            continue;
        }

        let b1 = bytes.get(i + 1).copied();
        let b2 = bytes.get(i + 2).copied();
        let (tok, len) = match (b, b1, b2) {
            (b'<', Some(b'<'), Some(b'=')) => (ArithTok::ShlEq, 3),
            (b'>', Some(b'>'), Some(b'=')) => (ArithTok::ShrEq, 3),
            (b'*', Some(b'*'), _) => (ArithTok::StarStar, 2),
            (b'+', Some(b'+'), _) => (ArithTok::PlusPlus, 2),
            (b'-', Some(b'-'), _) => (ArithTok::MinusMinus, 2),
            (b'&', Some(b'&'), _) => (ArithTok::AmpAmp, 2),
            (b'|', Some(b'|'), _) => (ArithTok::PipePipe, 2),
            (b'=', Some(b'='), _) => (ArithTok::EqEq, 2),
            (b'!', Some(b'='), _) => (ArithTok::BangEq, 2),
            (b'<', Some(b'='), _) => (ArithTok::Le, 2),
            (b'>', Some(b'='), _) => (ArithTok::Ge, 2),
            (b'<', Some(b'<'), _) => (ArithTok::Shl, 2),
            (b'>', Some(b'>'), _) => (ArithTok::Shr, 2),
            (b'+', Some(b'='), _) => (ArithTok::PlusEq, 2),
            (b'-', Some(b'='), _) => (ArithTok::MinusEq, 2),
            (b'*', Some(b'='), _) => (ArithTok::StarEq, 2),
            (b'/', Some(b'='), _) => (ArithTok::SlashEq, 2),
            (b'%', Some(b'='), _) => (ArithTok::PercentEq, 2),
            (b'&', Some(b'='), _) => (ArithTok::AmpEq, 2),
            (b'^', Some(b'='), _) => (ArithTok::CaretEq, 2),
            (b'|', Some(b'='), _) => (ArithTok::PipeEq, 2),
            (b'+', _, _) => (ArithTok::Plus, 1),
            (b'-', _, _) => (ArithTok::Minus, 1),
            (b'*', _, _) => (ArithTok::Star, 1),
            (b'/', _, _) => (ArithTok::Slash, 1),
            (b'%', _, _) => (ArithTok::Percent, 1),
            (b'!', _, _) => (ArithTok::Bang, 1),
            (b'~', _, _) => (ArithTok::Tilde, 1),
            (b'&', _, _) => (ArithTok::Amp, 1),
            (b'|', _, _) => (ArithTok::Pipe, 1),
            (b'^', _, _) => (ArithTok::Caret, 1),
            (b'<', _, _) => (ArithTok::Lt, 1),
            (b'>', _, _) => (ArithTok::Gt, 1),
            (b'=', _, _) => (ArithTok::Eq, 1),
            (b'?', _, _) => (ArithTok::Question, 1),
            (b':', _, _) => (ArithTok::Colon, 1),
            (b',', _, _) => (ArithTok::Comma, 1),
            (b'(', _, _) => (ArithTok::LParen, 1),
            (b')', _, _) => (ArithTok::RParen, 1),
            (b'[', _, _) => (ArithTok::LBracket, 1),
            (b']', _, _) => (ArithTok::RBracket, 1),
            _ => return Err(format!("arithmetic syntax error near `{}`", &src[i..])),
        };
        out.push(tok);
        i += len;
    }
    out.push(ArithTok::Eof);
    Ok(out)
}
