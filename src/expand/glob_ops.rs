//! Prefix/suffix stripping (`#`, `##`, `%`, `%%`) and O(N)-accelerated pattern replacement (`/`).

use crate::expand::glob::glob_match;

/// Strips shortest (`longest=false`, `#`) or longest (`longest=true`, `##`) matching prefix.
pub fn strip_prefix_glob(
    text: &str,
    pat: &str,
    longest: bool,
    nocase: bool,
    extglob: bool,
) -> String {
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(b, _)| b)
        .chain(std::iter::once(text.len()))
        .collect();
    if longest {
        for &b in boundaries.iter().rev() {
            if glob_match(pat, &text[..b], nocase, extglob) {
                return text[b..].to_owned();
            }
        }
    } else {
        for &b in &boundaries {
            if glob_match(pat, &text[..b], nocase, extglob) {
                return text[b..].to_owned();
            }
        }
    }
    text.to_owned()
}

/// Strips shortest (`longest=false`, `%`) or longest (`longest=true`, `%%`) matching suffix.
pub fn strip_suffix_glob(
    text: &str,
    pat: &str,
    longest: bool,
    nocase: bool,
    extglob: bool,
) -> String {
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(b, _)| b)
        .chain(std::iter::once(text.len()))
        .collect();
    if longest {
        for &b in &boundaries {
            if glob_match(pat, &text[b..], nocase, extglob) {
                return text[..b].to_owned();
            }
        }
    } else {
        for &b in boundaries.iter().rev() {
            if glob_match(pat, &text[b..], nocase, extglob) {
                return text[..b].to_owned();
            }
        }
    }
    text.to_owned()
}

/// Pattern replacement mode for `${var/pat/rep}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubstMode {
    First,
    All,
    Prefix,
    Suffix,
}

/// Replaces matching glob occurrences in `text` (longest match at earliest start, matching Bash).
/// When `patsub_repl` is true (Bash 5.2 default), unescaped `&` in `rep` expands to the match.
pub fn replace_glob(
    text: &str,
    pat: &str,
    rep: &str,
    mode: SubstMode,
    nocase: bool,
    extglob: bool,
    patsub_repl: bool,
) -> String {
    if pat.is_empty() {
        return text.to_owned();
    }
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(b, _)| b)
        .chain(std::iter::once(text.len()))
        .collect();

    match mode {
        SubstMode::Prefix => {
            for &end in bounds.iter().rev() {
                if glob_match(pat, &text[..end], nocase, extglob) {
                    let r = expand_patsub_rep(rep, &text[..end], patsub_repl);
                    return format!("{r}{}", &text[end..]);
                }
            }
            text.to_owned()
        }
        SubstMode::Suffix => {
            for &start in &bounds {
                if glob_match(pat, &text[start..], nocase, extglob) {
                    let r = expand_patsub_rep(rep, &text[start..], patsub_repl);
                    return format!("{}{r}", &text[..start]);
                }
            }
            text.to_owned()
        }
        SubstMode::First | SubstMode::All => {
            let fixed_len = fixed_pattern_char_len(pat, extglob);
            if fixed_len.is_some() && !nocase && is_pure_literal(pat) {
                let eff_rep = expand_patsub_rep(rep, pat, patsub_repl);
                return if mode == SubstMode::First {
                    text.replacen(pat, &eff_rep, 1)
                } else {
                    text.replace(pat, &eff_rep)
                };
            }
            let mut out = String::with_capacity(text.len());
            let mut idx = 0usize;
            while idx < bounds.len() {
                let start = bounds[idx];
                let mut matched_end_idx = None;
                if let Some(k) = fixed_len {
                    let end_idx = idx + k;
                    if end_idx < bounds.len()
                        && (k > 0 || idx == 0)
                        && glob_match(pat, &text[start..bounds[end_idx]], nocase, extglob)
                    {
                        matched_end_idx = Some(end_idx);
                    }
                } else {
                    for end_idx in (idx..bounds.len()).rev() {
                        let end = bounds[end_idx];
                        if end == start && idx > 0 {
                            continue;
                        }
                        if glob_match(pat, &text[start..end], nocase, extglob) {
                            matched_end_idx = Some(end_idx);
                            break;
                        }
                    }
                }
                if let Some(ei) = matched_end_idx {
                    out.push_str(&expand_patsub_rep(
                        rep,
                        &text[start..bounds[ei]],
                        patsub_repl,
                    ));
                    if mode == SubstMode::First {
                        out.push_str(&text[bounds[ei]..]);
                        return out;
                    }
                    if ei == idx {
                        if start < text.len() {
                            out.push(text[start..].chars().next().unwrap());
                        }
                        idx += 1;
                    } else {
                        idx = ei;
                    }
                } else {
                    if start < text.len() {
                        out.push(text[start..].chars().next().unwrap());
                    }
                    idx += 1;
                }
            }
            out
        }
    }
}

fn expand_patsub_rep(rep: &str, matched: &str, enabled: bool) -> String {
    if !enabled || (!rep.contains('&') && !rep.contains('\\')) {
        return rep.to_owned();
    }
    let mut out = String::with_capacity(rep.len() + matched.len());
    let mut chars = rep.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                if n == '&' || n == '\\' {
                    out.push(n);
                } else {
                    out.push('\\');
                    out.push(n);
                }
            } else {
                out.push('\\');
            }
        } else if c == '&' {
            out.push_str(matched);
        } else {
            out.push(c);
        }
    }
    out
}

fn is_pure_literal(pat: &str) -> bool {
    !pat.bytes()
        .any(|b| matches!(b, b'*' | b'?' | b'[' | b'\\' | b'@' | b'!' | b'+'))
}

/// Returns `Some(k)` if `pat` can only ever match strings of exact char length `k`.
fn fixed_pattern_char_len(pat: &str, extglob: bool) -> Option<usize> {
    let chars: Vec<char> = pat.chars().collect();
    let mut i = 0;
    let mut len = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => return None,
            '\\' => {
                i += if i + 1 < chars.len() { 2 } else { 1 };
                len += 1;
            }
            c if extglob
                && matches!(c, '?' | '+' | '@' | '!')
                && chars.get(i + 1) == Some(&'(') =>
            {
                return None;
            }
            '[' => {
                let mut j = i + 1;
                if matches!(chars.get(j), Some('!' | '^')) {
                    j += 1;
                }
                let mut first = true;
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == ']' && !first {
                        j += 1;
                        closed = true;
                        break;
                    }
                    first = false;
                    if chars[j] == '[' && chars.get(j + 1) == Some(&':') {
                        if let Some(rel) = chars[j + 2..].windows(2).position(|w| w == [':', ']']) {
                            j += rel + 4;
                            continue;
                        }
                    }
                    j += if chars[j] == '\\' && j + 1 < chars.len() {
                        2
                    } else {
                        1
                    };
                }
                i = if closed { j } else { i + 1 };
                len += 1;
            }
            _ => {
                i += 1;
                len += 1;
            }
        }
    }
    Some(len)
}
