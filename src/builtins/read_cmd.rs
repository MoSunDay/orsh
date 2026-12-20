//! Line and array input builtins: `read` (`-r -p -a -d -n -N -s -t -u`) and `mapfile`/`readarray`.

use std::io::Write;
use std::os::fd::RawFd;

use crate::exec::ExecFlow;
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
            for c in a[1..].chars() {
                match c {
                    'r' => raw_mode = true,
                    's' => silent = true,
                    'p' => {
                        prompt = args.get(i + 1).cloned();
                        i += 1;
                    }
                    'a' => {
                        arr_var = args.get(i + 1).cloned();
                        i += 1;
                    }
                    'd' => {
                        delim = args
                            .get(i + 1)
                            .and_then(|s| s.as_bytes().first().copied())
                            .unwrap_or(0);
                        i += 1;
                    }
                    'n' | 'N' => {
                        nchars = args.get(i + 1).and_then(|s| s.parse().ok());
                        i += 1;
                    }
                    't' => {
                        timeout_ms = args
                            .get(i + 1)
                            .and_then(|s| s.parse::<f64>().ok())
                            .map(|secs| (secs * 1000.0) as i32);
                        i += 1;
                    }
                    'u' => {
                        fd = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                        i += 1;
                    }
                    _ => {}
                }
            }
            i += 1;
        } else {
            break;
        }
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
                if b[0] == delim && nchars.is_none() {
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

pub fn cmd_mapfile(args: &[String], state: &mut ShellState) -> ExecFlow {
    let mut strip_delim = false;
    let mut delim = b'\n';
    let mut fd: RawFd = 0;
    let mut skip: usize = 0;
    let mut max_lines: Option<usize> = None;
    let mut origin: usize = 0;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-t" => strip_delim = true,
            "-d" => {
                delim = args
                    .get(idx + 1)
                    .and_then(|s| s.as_bytes().first().copied())
                    .unwrap_or(0);
                idx += 1;
            }
            "-u" => {
                fd = args.get(idx + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                idx += 1;
            }
            "-s" => {
                skip = args.get(idx + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                idx += 1;
            }
            "-n" => {
                max_lines = args
                    .get(idx + 1)
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0);
                idx += 1;
            }
            "-O" => {
                origin = args.get(idx + 1).and_then(|s| s.parse().ok()).unwrap_or(0);
                idx += 1;
            }
            "--" => {
                idx += 1;
                break;
            }
            _ => break,
        }
        idx += 1;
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
    let items: Vec<(Option<usize>, String)> = lines
        .into_iter()
        .skip(skip)
        .take(max_lines.unwrap_or(usize::MAX))
        .enumerate()
        .map(|(k, v)| (Some(origin + k), v))
        .collect();
    let _ = state
        .scopes
        .set_indexed_array(var_name, items, false, state.options.allexport);
    ExecFlow::Normal(0)
}
