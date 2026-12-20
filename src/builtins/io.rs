//! Output formatting builtins: `echo` and full Bash `printf`.

use std::io::Write;

use crate::exec::ExecFlow;
use crate::expand::split::printf_quote;
use crate::state::ShellState;

pub fn cmd_echo(args: &[String], state: &ShellState) -> ExecFlow {
    let mut no_nl = false;
    let mut interp = state.options.xpg_echo;
    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        if a.starts_with('-') && a.len() > 1 && a[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E'))
        {
            for c in a[1..].chars() {
                match c {
                    'n' => no_nl = true,
                    'e' => interp = true,
                    'E' => interp = false,
                    _ => {}
                }
            }
            idx += 1;
        } else {
            break;
        }
    }

    let joined = args[idx..].join(" ");
    let (rendered, stop) = if interp {
        expand_escapes(&joined, true)
    } else {
        (joined, false)
    };
    let mut out = std::io::stdout().lock();
    let res = if no_nl || stop {
        write!(out, "{rendered}")
    } else {
        writeln!(out, "{rendered}")
    };
    let _ = out.flush();
    ExecFlow::Normal(if res.is_ok() { 0 } else { 1 })
}

pub fn cmd_printf(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut target_var: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        if args[idx] == "-v" {
            if let Some(v) = args.get(idx + 1) {
                target_var = Some(v.clone());
                idx += 2;
                continue;
            }
            return ExecFlow::Normal(2);
        }
        if args[idx] == "--" {
            idx += 1;
            break;
        }
        break;
    }
    let Some(fmt) = args.get(idx) else {
        let _ = writeln!(
            std::io::stderr(),
            "orsh: printf: usage: printf [-v var] format [args]"
        );
        return ExecFlow::Normal(2);
    };
    let rest = &args[idx + 1..];
    let mut out = String::new();
    let mut arg_pos = 0usize;
    let mut status = 0;

    let start_elapsed = state.start_instant.elapsed().as_secs();
    loop {
        let start_arg = arg_pos;
        let stop = format_once(
            fmt,
            rest,
            &mut arg_pos,
            &mut out,
            &mut status,
            start_elapsed,
        );
        if stop || arg_pos >= rest.len() || arg_pos == start_arg {
            break;
        }
    }

    if let Some(var) = target_var {
        if let Err(e) = crate::state::dynvars::assign_printf_target(&var, out, state) {
            let _ = writeln!(std::io::stderr(), "orsh: printf: {e}");
            return ExecFlow::Normal(1);
        }
    } else {
        let mut stdout = std::io::stdout().lock();
        if write!(stdout, "{out}").is_err() {
            return ExecFlow::Normal(1);
        }
        let _ = stdout.flush();
    }
    ExecFlow::Normal(status)
}

fn format_once(
    fmt: &str,
    args: &[String],
    arg_pos: &mut usize,
    out: &mut String,
    status: &mut i32,
    start_elapsed: u64,
) -> bool {
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let (ch_str, consumed, stop) = decode_one_escape(&fmt[i + 1..], false);
            out.push_str(&ch_str);
            i += 1 + consumed;
            if stop {
                return true;
            }
            continue;
        }
        if bytes[i] != b'%' {
            let ch = fmt[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if bytes.get(i) == Some(&b'%') {
            out.push('%');
            i += 1;
            continue;
        }
        // Flags
        let mut left_align = false;
        let mut zero_pad = false;
        let mut plus_sign = false;
        let mut space_sign = false;
        let mut alt_form = false;
        while i < bytes.len() {
            match bytes[i] {
                b'-' => left_align = true,
                b'0' => zero_pad = true,
                b'+' => plus_sign = true,
                b' ' => space_sign = true,
                b'#' => alt_form = true,
                _ => break,
            }
            i += 1;
        }
        let width = parse_fmt_num(fmt, &mut i, args, arg_pos);
        let prec = if bytes.get(i) == Some(&b'.') {
            i += 1;
            Some(parse_fmt_num(fmt, &mut i, args, arg_pos).unwrap_or(0))
        } else {
            None
        };
        if bytes.get(i) == Some(&b'(') {
            if let Some(rel_end) = fmt[i + 1..].find(")T") {
                let time_fmt = &fmt[i + 1..i + 1 + rel_end];
                i += rel_end + 3;
                let raw_arg = next_arg(args, arg_pos);
                let s = crate::state::dynvars::format_printf_time(time_fmt, raw_arg, start_elapsed);
                out.push_str(&pad_str(&s, width, left_align, ' '));
                continue;
            }
        }
        let Some(&spec) = bytes.get(i) else { break };
        i += 1;
        let raw_arg = next_arg(args, arg_pos);
        let piece = match spec {
            b's' => {
                let s = match prec {
                    Some(p) => raw_arg.chars().take(p).collect::<String>(),
                    None => raw_arg.to_owned(),
                };
                pad_str(&s, width, left_align, ' ')
            }
            b'b' => {
                let (s, stop) = expand_escapes(raw_arg, true);
                out.push_str(&pad_str(&s, width, left_align, ' '));
                if stop {
                    return true;
                }
                continue;
            }
            b'q' => pad_str(&printf_quote(raw_arg), width, left_align, ' '),
            b'c' => {
                let ch = raw_arg
                    .chars()
                    .next()
                    .map_or_else(String::new, |c| c.to_string());
                pad_str(&ch, width, left_align, ' ')
            }
            b'd' | b'i' => {
                let n = parse_printf_i64(raw_arg, status);
                let sign = match (n < 0, plus_sign, space_sign) {
                    (true, _, _) => "-",
                    (false, true, _) => "+",
                    (false, false, true) => " ",
                    _ => "",
                };
                let digits = n.unsigned_abs().to_string();
                let body = format!("{sign}{digits}");
                format_num_padded(sign, &digits, &body, width, left_align, zero_pad)
            }
            b'u' | b'o' | b'x' | b'X' => {
                let u = parse_printf_u64(raw_arg, status);
                let (prefix, digits) = match spec {
                    b'u' => ("", format!("{u}")),
                    b'o' => (if alt_form && u != 0 { "0" } else { "" }, format!("{u:o}")),
                    b'x' => (if alt_form && u != 0 { "0x" } else { "" }, format!("{u:x}")),
                    b'X' => (if alt_form && u != 0 { "0X" } else { "" }, format!("{u:X}")),
                    _ => unreachable!(),
                };
                let body = format!("{prefix}{digits}");
                format_num_padded(prefix, &digits, &body, width, left_align, zero_pad)
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                let f = raw_arg.trim().parse::<f64>().unwrap_or_else(|_| {
                    if !raw_arg.is_empty() {
                        *status = 1;
                    }
                    0.0
                });
                let p = prec.unwrap_or(6);
                let s = match spec {
                    b'e' => format!("{f:.p$e}"),
                    b'E' => format!("{f:.p$E}"),
                    _ => format!("{f:.p$}"),
                };
                pad_str(
                    &s,
                    width,
                    left_align,
                    if zero_pad && !left_align { '0' } else { ' ' },
                )
            }
            other => format!("%{}", other as char),
        };
        out.push_str(&piece);
    }
    false
}

fn next_arg<'a>(args: &'a [String], pos: &mut usize) -> &'a str {
    let a = args.get(*pos).map(String::as_str).unwrap_or("");
    if *pos < args.len() {
        *pos += 1;
    }
    a
}

fn parse_fmt_num(fmt: &str, i: &mut usize, args: &[String], arg_pos: &mut usize) -> Option<usize> {
    let bytes = fmt.as_bytes();
    if bytes.get(*i) == Some(&b'*') {
        *i += 1;
        return next_arg(args, arg_pos).trim().parse::<usize>().ok();
    }
    let start = *i;
    while bytes.get(*i).is_some_and(u8::is_ascii_digit) {
        *i += 1;
    }
    (start < *i).then(|| fmt[start..*i].parse().unwrap_or(0))
}

fn parse_printf_i64(raw: &str, status: &mut i32) -> i64 {
    let t = raw.trim();
    if t.is_empty() {
        return 0;
    }
    if (t.starts_with('\'') || t.starts_with('"')) && t.len() >= 2 {
        return t[1..].chars().next().map(|c| c as i64).unwrap_or(0);
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).unwrap_or_else(|_| {
            *status = 1;
            0
        });
    }
    t.parse::<i64>().unwrap_or_else(|_| {
        *status = 1;
        0
    })
}

fn parse_printf_u64(raw: &str, status: &mut i32) -> u64 {
    let t = raw.trim();
    if t.is_empty() {
        return 0;
    }
    if let Ok(u) = t.parse::<u64>() {
        return u;
    }
    parse_printf_i64(raw, status) as u64
}

fn pad_str(s: &str, width: Option<usize>, left: bool, fill: char) -> String {
    let Some(w) = width else { return s.to_owned() };
    let len = s.chars().count();
    if len >= w {
        return s.to_owned();
    }
    let pad: String = std::iter::repeat_n(fill, w - len).collect();
    if left {
        format!("{s}{pad}")
    } else {
        format!("{pad}{s}")
    }
}

fn format_num_padded(
    prefix: &str,
    digits: &str,
    body: &str,
    width: Option<usize>,
    left: bool,
    zero_pad: bool,
) -> String {
    if zero_pad && !left {
        if let Some(w) = width {
            let total = prefix.len() + digits.len();
            if total < w {
                let zeros: String = std::iter::repeat_n('0', w - total).collect();
                return format!("{prefix}{zeros}{digits}");
            }
        }
    }
    pad_str(body, width, left, ' ')
}

fn expand_escapes(s: &str, allow_c: bool) -> (String, bool) {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let (decoded, consumed, stop) = decode_one_escape(&s[i + 1..], allow_c);
            out.push_str(&decoded);
            i += 1 + consumed;
            if stop {
                return (out, true);
            }
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, false)
}

fn decode_one_escape(rest: &str, allow_c: bool) -> (String, usize, bool) {
    let Some(ch) = rest.chars().next() else {
        return ("\\".to_owned(), 0, false);
    };
    match ch {
        'a' => ("\x07".into(), 1, false),
        'b' => ("\x08".into(), 1, false),
        'c' if allow_c => (String::new(), 1, true),
        'e' | 'E' => ("\x1b".into(), 1, false),
        'f' => ("\x0c".into(), 1, false),
        'n' => ("\n".into(), 1, false),
        'r' => ("\r".into(), 1, false),
        't' => ("\t".into(), 1, false),
        'v' => ("\x0b".into(), 1, false),
        '\\' => ("\\".into(), 1, false),
        '\'' if !allow_c => ("'".into(), 1, false),
        '"' if !allow_c => ("\"".into(), 1, false),
        'x' => {
            let hex: String = rest[1..]
                .chars()
                .take(2)
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if let Ok(v) = u8::from_str_radix(&hex, 16) {
                ((v as char).to_string(), 1 + hex.len(), false)
            } else {
                ("\\x".into(), 1, false)
            }
        }
        '0'..='7' => {
            let oct: String = rest
                .chars()
                .take(3)
                .take_while(|c| ('0'..='7').contains(c))
                .collect();
            let v = u32::from_str_radix(&oct, 8).unwrap_or(0) as u8;
            ((v as char).to_string(), oct.len(), false)
        }
        other => (format!("\\{other}"), other.len_utf8(), false),
    }
}
