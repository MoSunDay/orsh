//! Zsh extended history format parser & serializer.
//!
//! Handles:
//! - Extended records: `: <timestamp>:<elapsed>;<command>`
//! - Plain-line fallback records (bash/sh history compatibility)
//! - Multiline continuations terminated by trailing `\`
//! - Zsh `0x83` metafy byte escaping (`0x83`, `b ^ 0x20`) for UTF-8/high bytes

/// A parsed history record before compact arena insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRecord {
    pub timestamp: u64,
    pub elapsed: u32,
    pub command: String,
}

/// Zsh Meta escape prefix byte.
pub const ZSH_META: u8 = 0x83;

/// Returns true if `b` must be metafied when writing Zsh history files.
///
/// Matches Zsh's `imeta()` table (`0x00`, `0x83..=0x9e`, `0xa0`) so multi-byte
/// UTF-8 (e.g. CJK) round-trips losslessly with real `zsh`.
#[inline]
pub fn needs_zsh_metafy(b: u8) -> bool {
    b == 0x00 || (0x83..=0x9e).contains(&b) || b == 0xa0
}

/// Decodes Zsh `0x83` metafied bytes into raw UTF-8 bytes.
/// Fast-paths slices containing no `0x83` byte without extra work.
pub fn unmetafy_zsh(input: &[u8]) -> Vec<u8> {
    if !input.contains(&ZSH_META) {
        return input.to_vec();
    }
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == ZSH_META && i + 1 < input.len() {
            out.push(input[i + 1] ^ 0x20);
            i += 2;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

/// Encodes raw bytes with Zsh `0x83` metafy escaping.
pub fn metafy_zsh(input: &[u8]) -> Vec<u8> {
    if !input.iter().copied().any(needs_zsh_metafy) {
        return input.to_vec();
    }
    let mut out = Vec::with_capacity(input.len() + 8);
    for &b in input {
        if needs_zsh_metafy(b) {
            out.push(ZSH_META);
            out.push(b ^ 0x20);
        } else {
            out.push(b);
        }
    }
    out
}

/// Parses an extended Zsh header prefix `: <ts>:<elapsed>;` from `line`.
/// Returns `Some((timestamp, elapsed, rest_after_semicolon))` on match.
#[inline]
pub fn parse_extended_header(line: &[u8]) -> Option<(u64, u32, &[u8])> {
    if line.len() < 5 || line[0] != b':' || line[1] != b' ' {
        return None;
    }
    let mut i = 2;
    let ts_start = i;
    while i < line.len() && line[i].is_ascii_digit() {
        i += 1;
    }
    if i == ts_start || i >= line.len() || line[i] != b':' {
        return None;
    }
    let ts = parse_u64_ascii(&line[ts_start..i])?;
    i += 1; // skip ':'

    let el_start = i;
    while i < line.len() && line[i].is_ascii_digit() {
        i += 1;
    }
    if i == el_start || i >= line.len() || line[i] != b';' {
        return None;
    }
    let elapsed = parse_u64_ascii(&line[el_start..i])? as u32;
    Some((ts, elapsed, &line[i + 1..]))
}

#[inline]
fn parse_u64_ascii(digits: &[u8]) -> Option<u64> {
    let mut acc: u64 = 0;
    for &d in digits {
        let v = (d.wrapping_sub(b'0')) as u64;
        if v > 9 {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(v)?;
    }
    Some(acc)
}

/// Counts trailing backslashes at the end of a physical line.
#[inline]
fn has_continuation_backslash(line: &[u8]) -> bool {
    let mut count = 0usize;
    for &b in line.iter().rev() {
        if b == b'\\' {
            count += 1;
        } else {
            break;
        }
    }
    count % 2 == 1
}

/// Decodes raw byte slice into UTF-8 string (unmetafying Zsh `0x83` first,
/// and falling back cleanly via lossy UTF-8 if invalid bytes are present).
fn decode_zsh_bytes(raw: &[u8]) -> String {
    if !raw.contains(&ZSH_META) {
        return match std::str::from_utf8(raw) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(raw).into_owned(),
        };
    }
    let unm = unmetafy_zsh(raw);
    match String::from_utf8(unm) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    }
}

/// Streams parsed `(timestamp, elapsed, command)` records directly into a visitor,
/// avoiding intermediate `Vec<ParsedRecord>` allocations on large history files.
pub fn parse_zsh_history_streaming<F>(raw: &[u8], mut on_record: F)
where
    F: FnMut(u64, u32, &str),
{
    let mut pos = 0usize;
    let len = raw.len();
    let mut cont_buf: Vec<u8> = Vec::new();

    while pos < len {
        let line_start = pos;
        let rel_nl = raw[pos..].iter().position(|&b| b == b'\n');
        let mut line_end = match rel_nl {
            Some(off) => {
                pos += off + 1;
                line_start + off
            }
            None => {
                pos = len;
                len
            }
        };
        if line_end > line_start && raw[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        let line = &raw[line_start..line_end];
        if line.is_empty() {
            continue;
        }

        let (ts, elapsed, first_body) = match parse_extended_header(line) {
            Some((t, e, body)) => (t, e, body),
            None => (0, 0, line),
        };

        if !has_continuation_backslash(first_body) {
            // Fast single-line path: zero copy when ASCII or valid UTF-8 with no 0x83.
            if first_body.is_ascii() || !first_body.contains(&ZSH_META) {
                if let Ok(s) = std::str::from_utf8(first_body) {
                    if !s.is_empty() {
                        on_record(ts, elapsed, s);
                    }
                    continue;
                }
            }
            let decoded = decode_zsh_bytes(first_body);
            if !decoded.is_empty() {
                on_record(ts, elapsed, &decoded);
            }
            continue;
        }

        // Multiline record: accumulate until a physical line without odd trailing '\'
        cont_buf.clear();
        cont_buf.extend_from_slice(&first_body[..first_body.len() - 1]);
        while pos < len {
            cont_buf.push(b'\n');
            let next_start = pos;
            while pos < len && raw[pos] != b'\n' {
                pos += 1;
            }
            let mut next_end = pos;
            if pos < len && raw[pos] == b'\n' {
                pos += 1;
            }
            if next_end > next_start && raw[next_end - 1] == b'\r' {
                next_end -= 1;
            }
            let next_line = &raw[next_start..next_end];
            if has_continuation_backslash(next_line) {
                cont_buf.extend_from_slice(&next_line[..next_line.len() - 1]);
            } else {
                cont_buf.extend_from_slice(next_line);
                break;
            }
        }
        let decoded = decode_zsh_bytes(&cont_buf);
        if !decoded.is_empty() {
            on_record(ts, elapsed, &decoded);
        }
    }
}

/// Parses an entire Zsh history byte buffer into owned records.
pub fn parse_zsh_history(raw: &[u8]) -> Vec<ParsedRecord> {
    let mut out = Vec::new();
    parse_zsh_history_streaming(raw, |timestamp, elapsed, cmd| {
        out.push(ParsedRecord {
            timestamp,
            elapsed,
            command: cmd.to_owned(),
        });
    });
    out
}

/// Formats a single command record into Zsh extended history bytes (`: ts:el;cmd\n`),
/// encoding embedded newlines as `\\\n` and metafying Zsh-special bytes.
pub fn format_extended_record(cmd: &str, timestamp: u64, elapsed: u32) -> Vec<u8> {
    let header = format!(": {timestamp}:{elapsed};");
    let mut escaped = String::with_capacity(cmd.len() + 8);
    let mut lines = cmd.split('\n').peekable();
    while let Some(part) = lines.next() {
        escaped.push_str(part);
        if lines.peek().is_some() {
            escaped.push_str("\\\n");
        }
    }
    let body = metafy_zsh(escaped.as_bytes());
    let mut out = Vec::with_capacity(header.len() + body.len() + 1);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(&body);
    out.push(b'\n');
    out
}
