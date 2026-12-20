//! Bash Stage 1: Brace expansion (`{a,b}`, `{1..10..2}`, `{01..05}`, `{a..z}`, nested).

const MAX_BRACE_RESULTS: usize = 65_536;

/// Expands all unquoted brace expressions in `word` into one or more words.
pub fn expand_braces(word: &str) -> Vec<String> {
    if !word.contains('{') || !word.contains('}') {
        return vec![word.to_owned()];
    }
    expand_one(word)
}

fn expand_one(word: &str) -> Vec<String> {
    let Some((open, close, items)) = find_first_brace(word) else {
        return vec![word.to_owned()];
    };
    let prefix = &word[..open];
    let suffix = &word[close + 1..];
    let suffix_expanded = expand_one(suffix);

    let mut out = Vec::new();
    for item in items {
        let item_expanded = expand_one(&item);
        for ie in &item_expanded {
            for se in &suffix_expanded {
                if out.len() >= MAX_BRACE_RESULTS {
                    return out;
                }
                let mut s = String::with_capacity(prefix.len() + ie.len() + se.len());
                s.push_str(prefix);
                s.push_str(ie);
                s.push_str(se);
                out.push(s);
            }
        }
    }
    out
}

fn find_first_brace(word: &str) -> Option<(usize, usize, Vec<String>)> {
    let bytes = word.as_bytes();
    let mut i = 0;
    let mut in_sq = false;
    let mut in_dq = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !in_sq {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
            i += 1;
            continue;
        }
        if b == b'"' && !in_sq {
            in_dq = !in_dq;
            i += 1;
            continue;
        }
        if !in_sq && !in_dq {
            // Skip `${...}`, `$(...)`, and `` `...` `` so substitutions are not brace-expanded outside.
            if b == b'`' {
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                i += 1;
                continue;
            }
            if b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                if let Some(end) = skip_balanced_braces(bytes, i + 1) {
                    i = end + 1;
                    continue;
                }
            }
            if b == b'$' && bytes.get(i + 1) == Some(&b'(') {
                if let Some(end) = skip_balanced_parens(bytes, i + 1) {
                    i = end + 1;
                    continue;
                }
            }
            if b == b'{' {
                if let Some((close, items)) = parse_brace_body(word, i) {
                    return Some((i, close, items));
                }
            }
        }
        i += 1;
    }
    None
}

fn skip_balanced_braces(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    let mut in_sq = false;
    let mut in_dq = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !in_sq {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
        } else if b == b'"' && !in_sq {
            in_dq = !in_dq;
        } else if !in_sq && !in_dq {
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_brace_body(word: &str, open: usize) -> Option<(usize, Vec<String>)> {
    let bytes = word.as_bytes();
    let mut i = open + 1;
    let mut depth = 0usize;
    let mut in_sq = false;
    let mut in_dq = false;
    let mut commas = Vec::new();
    let mut close = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !in_sq {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
            i += 1;
            continue;
        }
        if b == b'"' && !in_sq {
            in_dq = !in_dq;
            i += 1;
            continue;
        }
        if !in_sq && !in_dq {
            match b {
                b'{' => depth += 1,
                b'}' => {
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => commas.push(i),
                _ => {}
            }
        }
        i += 1;
    }

    let close = close?;
    if !commas.is_empty() {
        let mut items = Vec::with_capacity(commas.len() + 1);
        let mut seg_start = open + 1;
        for cpos in commas {
            items.push(word[seg_start..cpos].to_owned());
            seg_start = cpos + 1;
        }
        items.push(word[seg_start..close].to_owned());
        return Some((close, items));
    }

    let inner = &word[open + 1..close];
    expand_sequence(inner).map(|items| (close, items))
}

fn expand_sequence(inner: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = inner.split("..").collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let a = parts[0];
    let b = parts[1];
    let step_opt = parts.get(2).copied();

    // Numeric sequence `{start..end[..step]}`
    if let (Ok(start), Ok(end)) = (a.parse::<i64>(), b.parse::<i64>()) {
        let step_raw = match step_opt {
            Some(s) => s.parse::<i64>().ok()?,
            None => 1,
        };
        if step_raw == 0 {
            return None;
        }
        let step = step_raw.abs();
        let pad_width = zero_pad_width(a).max(zero_pad_width(b));
        let mut out = Vec::new();
        let mut cur = start;
        if start <= end {
            while cur <= end && out.len() < MAX_BRACE_RESULTS {
                out.push(format_padded(cur, pad_width));
                match cur.checked_add(step) {
                    Some(n) => cur = n,
                    None => break,
                }
            }
        } else {
            while cur >= end && out.len() < MAX_BRACE_RESULTS {
                out.push(format_padded(cur, pad_width));
                match cur.checked_sub(step) {
                    Some(n) => cur = n,
                    None => break,
                }
            }
        }
        return Some(out);
    }

    // Single ASCII letter sequence `{a..z[..step]}`
    if a.len() == 1 && b.len() == 1 {
        let ca = a.as_bytes()[0];
        let cb = b.as_bytes()[0];
        if ca.is_ascii_alphabetic() && cb.is_ascii_alphabetic() {
            let step = match step_opt {
                Some(s) => s.parse::<i64>().ok()?.abs().max(1) as u8,
                None => 1,
            };
            let mut out = Vec::new();
            let mut cur = ca as i16;
            let end = cb as i16;
            if cur <= end {
                while cur <= end {
                    out.push(escape_seq_char(cur as u8 as char));
                    cur += step as i16;
                }
            } else {
                while cur >= end {
                    out.push(escape_seq_char(cur as u8 as char));
                    cur -= step as i16;
                }
            }
            return Some(out);
        }
    }
    None
}

fn escape_seq_char(ch: char) -> String {
    if matches!(ch, '`' | '"' | '\'') {
        format!("\\{ch}")
    } else {
        ch.to_string()
    }
}

fn skip_balanced_parens(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    let mut in_sq = false;
    let mut in_dq = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !in_sq {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
        } else if b == b'"' && !in_sq {
            in_dq = !in_dq;
        } else if !in_sq && !in_dq {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn zero_pad_width(s: &str) -> usize {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.len() > 1 && digits.starts_with('0') {
        s.len()
    } else {
        0
    }
}

fn format_padded(n: i64, width: usize) -> String {
    if width == 0 {
        return n.to_string();
    }
    if n < 0 {
        format!("-{:0>w$}", n.unsigned_abs(), w = width.saturating_sub(1))
    } else {
        format!("{n:0>width$}")
    }
}
