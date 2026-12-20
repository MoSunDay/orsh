//! Glob pattern matching (`*`, `?`, `[...]`, extglob) and parameter prefix/suffix stripping & substitution.

/// Matches a Bash glob pattern (with optional `nocase` and `extglob`) against `text`.
pub fn glob_match(pattern: &str, text: &str, nocase: bool, extglob: bool) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    match_slice(&p, &t, nocase, extglob)
}

fn match_slice(p: &[char], t: &[char], nocase: bool, extglob: bool) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }

    // Extglob `@(...)`, `!(...)`, `?(...)`, `*(...)`, `+(...)`
    if extglob && p.len() >= 3 && matches!(p[0], '@' | '!' | '?' | '*' | '+') && p[1] == '(' {
        if let Some((close, alts)) = parse_extglob_group(p) {
            let op = p[0];
            let rest_p = &p[close + 1..];
            return match_extglob(op, &alts, rest_p, t, nocase, extglob);
        }
    }

    match p[0] {
        '\\' => {
            if p.len() == 1 {
                return t == ['\\'];
            }
            !t.is_empty()
                && ch_eq(p[1], t[0], nocase)
                && match_slice(&p[2..], &t[1..], nocase, extglob)
        }
        '*' => {
            let mut next = 1;
            while next < p.len() && p[next] == '*' {
                next += 1;
            }
            let rest_p = &p[next..];
            if rest_p.is_empty() {
                return true;
            }
            for i in 0..=t.len() {
                if match_slice(rest_p, &t[i..], nocase, extglob) {
                    return true;
                }
            }
            false
        }
        '?' => !t.is_empty() && match_slice(&p[1..], &t[1..], nocase, extglob),
        '[' => {
            if let Some((consumed, matched)) = match_bracket_class(p, t, nocase) {
                matched && match_slice(&p[consumed..], &t[1..], nocase, extglob)
            } else {
                !t.is_empty() && t[0] == '[' && match_slice(&p[1..], &t[1..], nocase, extglob)
            }
        }
        c => {
            !t.is_empty()
                && ch_eq(c, t[0], nocase)
                && match_slice(&p[1..], &t[1..], nocase, extglob)
        }
    }
}

fn parse_extglob_group(p: &[char]) -> Option<(usize, Vec<Vec<char>>)> {
    let mut depth = 0usize;
    let mut alts = Vec::new();
    let mut cur = Vec::new();
    let mut i = 2;
    while i < p.len() {
        if p[i] == '\\' && i + 1 < p.len() {
            cur.push(p[i]);
            cur.push(p[i + 1]);
            i += 2;
            continue;
        }
        if p[i] == '(' {
            depth += 1;
            cur.push('(');
        } else if p[i] == ')' {
            if depth == 0 {
                alts.push(cur);
                return Some((i, alts));
            }
            depth -= 1;
            cur.push(')');
        } else if p[i] == '|' && depth == 0 {
            alts.push(std::mem::take(&mut cur));
        } else {
            cur.push(p[i]);
        }
        i += 1;
    }
    None
}

fn match_extglob(
    op: char,
    alts: &[Vec<char>],
    rest_p: &[char],
    t: &[char],
    nocase: bool,
    extglob: bool,
) -> bool {
    let matches_any = |sub: &[char]| alts.iter().any(|a| match_slice(a, sub, nocase, extglob));
    match op {
        '@' => (0..=t.len())
            .any(|k| matches_any(&t[..k]) && match_slice(rest_p, &t[k..], nocase, extglob)),
        '!' => (0..=t.len())
            .any(|k| !matches_any(&t[..k]) && match_slice(rest_p, &t[k..], nocase, extglob)),
        '?' => {
            match_slice(rest_p, t, nocase, extglob)
                || (0..=t.len())
                    .any(|k| matches_any(&t[..k]) && match_slice(rest_p, &t[k..], nocase, extglob))
        }
        '*' => {
            if match_slice(rest_p, t, nocase, extglob) {
                return true;
            }
            (1..=t.len()).any(|k| {
                matches_any(&t[..k]) && match_extglob('*', alts, rest_p, &t[k..], nocase, extglob)
            })
        }
        '+' => (1..=t.len()).any(|k| {
            matches_any(&t[..k]) && match_extglob('*', alts, rest_p, &t[k..], nocase, extglob)
        }),
        _ => false,
    }
}

fn match_bracket_class(p: &[char], t: &[char], nocase: bool) -> Option<(usize, bool)> {
    if t.is_empty() {
        return None;
    }
    let ch = t[0];
    let mut i = 1;
    let negated = if p.get(i).is_some_and(|&c| c == '!' || c == '^') {
        i += 1;
        true
    } else {
        false
    };
    let mut hit = false;
    let mut first = true;
    while i < p.len() {
        if p[i] == ']' && !first {
            return Some((i + 1, hit ^ negated));
        }
        first = false;
        if p[i] == '[' && p.get(i + 1) == Some(&':') {
            if let Some(end) = p[i + 2..].windows(2).position(|w| w == [':', ']']) {
                let name: String = p[i + 2..i + 2 + end].iter().collect();
                if matches_posix_class(&name, ch) {
                    hit = true;
                }
                i += 2 + end + 2;
                continue;
            }
        }
        let c = if p[i] == '\\' && i + 1 < p.len() {
            i += 1;
            p[i]
        } else {
            p[i]
        };
        if p.get(i + 1) == Some(&'-') && p.get(i + 2).is_some_and(|&hi| hi != ']') {
            let hi = p[i + 2];
            if in_range(ch, c, hi, nocase) {
                hit = true;
            }
            i += 3;
        } else {
            if ch_eq(c, ch, nocase) {
                hit = true;
            }
            i += 1;
        }
    }
    None
}

fn ch_eq(a: char, b: char, nocase: bool) -> bool {
    if nocase {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

fn in_range(ch: char, lo: char, hi: char, nocase: bool) -> bool {
    if nocase {
        let c = ch.to_ascii_lowercase();
        c >= lo.to_ascii_lowercase() && c <= hi.to_ascii_lowercase()
    } else {
        ch >= lo && ch <= hi
    }
}

fn matches_posix_class(name: &str, ch: char) -> bool {
    match name {
        "alnum" => ch.is_ascii_alphanumeric(),
        "alpha" => ch.is_ascii_alphabetic(),
        "blank" => ch == ' ' || ch == '\t',
        "digit" => ch.is_ascii_digit(),
        "lower" => ch.is_ascii_lowercase(),
        "upper" => ch.is_ascii_uppercase(),
        "space" => ch.is_ascii_whitespace(),
        "xdigit" => ch.is_ascii_hexdigit(),
        "punct" => ch.is_ascii_punctuation(),
        "graph" => ch.is_ascii_graphic(),
        "print" => ch.is_ascii_graphic() || ch == ' ',
        _ => false,
    }
}

pub use crate::expand::glob_ops::{replace_glob, strip_prefix_glob, strip_suffix_glob, SubstMode};
