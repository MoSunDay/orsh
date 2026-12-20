//! Line and array input builtins: `read` (`-r -p -a -d -n -N -s -t -u`) and `mapfile`/`readarray`.

use std::io::Write;
use std::os::fd::RawFd;

use crate::exec::ExecFlow;
use crate::expand::split::shell_quote;
use crate::jobs::JobTable;
use crate::state::ShellState;
use crate::sys::fd::{read_all_fd, read_fd_once};
use crate::sys::tty::{get_termios, is_tty, poll_readable, set_termios};

pub fn cmd_read(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut raw_mode = false;
    let mut silent = false;
    let mut prompt: Option<String> = None;
    let mut arr_var: Option<String> = None;
    let mut delim = b'\n';
    let mut nchars: Option<usize> = None;
    let mut exact_nchars = false;
    let mut timeout_ms: Option<i32> = None;
    let mut fd: RawFd = 0;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            i += 1;
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                match c {
                    'r' => raw_mode = true,
                    's' => silent = true,
                    'e' => {}
                    'p' | 'a' | 'd' | 'n' | 'N' | 't' | 'u' | 'i' => {
                        let rest = chars.as_str();
                        let optarg = if !rest.is_empty() {
                            Some(rest.to_owned())
                        } else {
                            i += 1;
                            args.get(i).cloned()
                        };
                        match c {
                            'p' => prompt = optarg,
                            'a' => arr_var = optarg,
                            'd' => {
                                delim = optarg
                                    .as_deref()
                                    .and_then(|s| s.as_bytes().first().copied())
                                    .unwrap_or(0);
                            }
                            'n' | 'N' => {
                                nchars = optarg.as_deref().and_then(|s| s.parse().ok());
                                exact_nchars = c == 'N';
                            }
                            't' => {
                                timeout_ms = optarg
                                    .as_deref()
                                    .and_then(|s| s.parse::<f64>().ok())
                                    .map(|secs| (secs * 1000.0) as i32);
                            }
                            'u' => {
                                let Some(val) = optarg else {
                                    let _ = writeln!(
                                        std::io::stderr(),
                                        "orsh: read: -u: option requires an argument"
                                    );
                                    return ExecFlow::Normal(2);
                                };
                                match val.parse::<RawFd>() {
                                    Ok(f) if f >= 0 => fd = f,
                                    _ => {
                                        let _ = writeln!(
                                            std::io::stderr(),
                                            "orsh: read: {val}: invalid file descriptor specification"
                                        );
                                        return ExecFlow::Normal(1);
                                    }
                                }
                            }
                            _ => {}
                        }
                        break;
                    }
                    _ => {}
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    if timeout_ms == Some(0) {
        return ExecFlow::Normal(i32::from(!poll_readable(fd, 0).unwrap_or(false)));
    }

    if let Some(ref p) = prompt {
        if is_tty(fd) {
            let _ = write!(std::io::stderr(), "{p}");
            let _ = std::io::stderr().flush();
        }
    }

    let saved_term = if silent && is_tty(fd) {
        get_termios(fd).ok().inspect(|orig| {
            let mut noecho = *orig;
            noecho.raw.c_lflag &= !libc::ECHO;
            let _ = set_termios(fd, &noecho);
        })
    } else {
        None
    };

    let mut line_bytes = Vec::new();
    let mut eof = false;
    let mut timed_out = false;
    let mut b = [0u8; 1];
    loop {
        if let Some(lim) = nchars {
            if line_bytes.len() >= lim {
                break;
            }
        }
        if let Some(ms) = timeout_ms {
            if !poll_readable(fd, ms).unwrap_or(false) {
                timed_out = true;
                break;
            }
        }
        match read_fd_once(fd, &mut b) {
            Ok(0) => {
                eof = true;
                break;
            }
            Ok(_) => {
                if !exact_nchars && b[0] == delim {
                    break;
                }
                if !raw_mode && b[0] == b'\\' {
                    if read_fd_once(fd, &mut b).unwrap_or(0) == 0 {
                        eof = true;
                        break;
                    }
                    if b[0] != b'\n' {
                        line_bytes.push(b[0]);
                    }
                } else {
                    line_bytes.push(b[0]);
                }
            }
            Err(_) => {
                eof = true;
                break;
            }
        }
    }

    if let Some(orig) = saved_term {
        let _ = set_termios(fd, &orig);
        let _ = writeln!(std::io::stderr());
    }
    if timed_out {
        return ExecFlow::Normal(142);
    }

    let line = String::from_utf8_lossy(&line_bytes).into_owned();
    let ifs = state.ifs();
    if let Some(arr) = arr_var {
        let fields = split_read_fields(&line, &ifs, None);
        let items: Vec<(Option<usize>, String)> = fields.into_iter().map(|v| (None, v)).collect();
        let _ = state
            .scopes
            .set_indexed_array(&arr, items, false, state.options.allexport);
    } else if i >= args.len() {
        let _ = state.set_var("REPLY", line);
    } else {
        let vars = &args[i..];
        let fields = split_read_fields(&line, &ifs, Some(vars.len()));
        for (idx, var) in vars.iter().enumerate() {
            let val = fields.get(idx).cloned().unwrap_or_default();
            let _ = state.set_var(var, val);
        }
    }
    ExecFlow::Normal(if eof && line_bytes.is_empty() { 1 } else { 0 })
}

fn split_read_fields(line: &str, ifs: &str, max_vars: Option<usize>) -> Vec<String> {
    if ifs.is_empty() {
        return vec![line.to_owned()];
    }
    let ifs_ws: Vec<char> = ifs
        .chars()
        .filter(|c| matches!(c, ' ' | '\t' | '\n'))
        .collect();
    let ifs_non_ws: Vec<char> = ifs
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n'))
        .collect();
    let trimmed = line.trim_matches(|c| ifs_ws.contains(&c));
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut fields = Vec::new();
    let mut rest = trimmed;
    loop {
        if max_vars.is_some_and(|m| fields.len() + 1 == m) {
            fields.push(rest.trim_end_matches(|c| ifs_ws.contains(&c)).to_owned());
            break;
        }
        let split_at = rest.find(|c| ifs_ws.contains(&c) || ifs_non_ws.contains(&c));
        match split_at {
            None => {
                fields.push(rest.to_owned());
                break;
            }
            Some(pos) => {
                fields.push(rest[..pos].to_owned());
                let after = &rest[pos..];
                let mut chars = after.char_indices().peekable();
                let mut skip_end = 0;
                while let Some(&(ci, ch)) = chars.peek() {
                    if ifs_ws.contains(&ch) {
                        skip_end = ci + ch.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                if let Some(&(ci, ch)) = chars.peek() {
                    if ifs_non_ws.contains(&ch) {
                        skip_end = ci + ch.len_utf8();
                        chars.next();
                        while let Some(&(ci2, ch2)) = chars.peek() {
                            if ifs_ws.contains(&ch2) {
                                skip_end = ci2 + ch2.len_utf8();
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                }
                rest = &after[skip_end..];
                if rest.is_empty() {
                    break;
                }
            }
        }
    }
    fields
}

pub fn cmd_mapfile(args: &[String], state: &mut ShellState, jobs: &mut JobTable) -> ExecFlow {
    let mut strip_delim = false;
    let mut delim = b'\n';
    let mut fd: RawFd = 0;
    let mut skip: usize = 0;
    let mut max_lines: Option<usize> = None;
    let mut origin: usize = 0;
    let mut callback: Option<String> = None;
    let mut quantum: usize = 5000;
    let mut idx = 0;
    while idx < args.len() {
        let a = &args[idx];
        if a == "--" {
            idx += 1;
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            let mut chars = a[1..].chars();
            while let Some(c) = chars.next() {
                match c {
                    't' => strip_delim = true,
                    'd' | 'u' | 's' | 'n' | 'O' | 'C' | 'c' => {
                        let rest = chars.as_str();
                        let val = if !rest.is_empty() {
                            Some(rest.to_owned())
                        } else {
                            idx += 1;
                            args.get(idx).cloned()
                        };
                        match c {
                            'd' => {
                                delim = val
                                    .as_deref()
                                    .and_then(|s| s.as_bytes().first().copied())
                                    .unwrap_or(0);
                            }
                            'u' => fd = val.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0),
                            's' => skip = val.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0),
                            'n' => {
                                max_lines = val
                                    .as_deref()
                                    .and_then(|s| s.parse().ok())
                                    .filter(|&n| n > 0)
                            }
                            'O' => {
                                origin = val.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0)
                            }
                            'C' => callback = val,
                            'c' => {
                                quantum =
                                    val.as_deref().and_then(|s| s.parse().ok()).unwrap_or(5000)
                            }
                            _ => {}
                        }
                        break;
                    }
                    _ => {}
                }
            }
            idx += 1;
        } else {
            break;
        }
    }
    let var_name = args.get(idx).map(String::as_str).unwrap_or("MAPFILE");
    let raw = read_all_fd(fd).unwrap_or_default();
    let mut lines = Vec::new();
    let mut start = 0;
    for (p, &byte) in raw.iter().enumerate() {
        if byte == delim {
            let end = if strip_delim { p } else { p + 1 };
            lines.push(String::from_utf8_lossy(&raw[start..end]).into_owned());
            start = p + 1;
        }
    }
    if start < raw.len() {
        lines.push(String::from_utf8_lossy(&raw[start..]).into_owned());
    }
    let selected: Vec<String> = lines
        .into_iter()
        .skip(skip)
        .take(max_lines.unwrap_or(usize::MAX))
        .collect();
    let mut items: Vec<(Option<usize>, String)> = Vec::with_capacity(selected.len());
    for (k, v) in selected.into_iter().enumerate() {
        let elem_idx = origin + k;
        if let Some(ref cb) = callback {
            if quantum > 0 && (k + 1) % quantum == 0 {
                let cmd = format!("{cb} {elem_idx} {}", shell_quote(&v));
                let _ = crate::exec::eval_str(&cmd, state, jobs);
            }
        }
        items.push((Some(elem_idx), v));
    }
    let _ = state
        .scopes
        .set_indexed_array(var_name, items, false, state.options.allexport);
    ExecFlow::Normal(0)
}
