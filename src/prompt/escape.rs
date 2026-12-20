//! Full Zsh `%` prompt escape and conditional `%(X.t.f)` renderer.

use crate::prompt::colors::{ansi_color_code, expand_omz_color_vars, format_date, LocalTime};
use crate::prompt::git::VcsInfo;

/// Runtime inputs needed to expand a Zsh prompt string.
#[derive(Debug, Clone)]
pub struct PromptContext {
    pub user: String,
    pub hostname: String,
    pub cwd: String,
    pub home: String,
    pub last_status: i32,
    pub is_root: bool,
    pub job_count: usize,
    pub shlvl: i32,
    pub history_num: usize,
    pub virtualenv: Option<String>,
    pub vcs: Option<VcsInfo>,
    /// Optional fixed `(hour, min, sec, year, mon, day)` for deterministic tests.
    pub fixed_time: Option<(u32, u32, u32, i32, u32, u32)>,
}

impl PromptContext {
    /// Reads local wall-clock time via `libc::localtime_r` (or returns `fixed_time`).
    pub fn local_time(&self) -> LocalTime {
        if let Some((hour, min, sec, year, mon, day)) = self.fixed_time {
            return LocalTime {
                year,
                mon,
                day,
                hour,
                min,
                sec,
            };
        }
        unsafe {
            let mut now: libc::time_t = 0;
            libc::time(&mut now);
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&now, &mut tm);
            LocalTime {
                year: tm.tm_year + 1900,
                mon: (tm.tm_mon + 1) as u32,
                day: tm.tm_mday as u32,
                hour: tm.tm_hour as u32,
                min: tm.tm_min as u32,
                sec: tm.tm_sec as u32,
            }
        }
    }

    /// Formats `cwd` with leading `$HOME` replaced by `~`.
    pub fn tilde_cwd(&self) -> String {
        if !self.home.is_empty() {
            if self.cwd == self.home {
                return "~".to_owned();
            }
            if let Some(rest) = self.cwd.strip_prefix(&self.home) {
                if rest.starts_with('/') {
                    return format!("~{rest}");
                }
            }
        }
        self.cwd.clone()
    }

    /// Returns short hostname (up to the first `.`).
    pub fn short_host(&self) -> &str {
        self.hostname.split('.').next().unwrap_or(&self.hostname)
    }

    /// Returns the last `n` components of a path (`0` means full path).
    pub fn tail_components(path: &str, n: usize) -> String {
        if n == 0 || path == "/" || path == "~" {
            return path.to_owned();
        }
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return "/".to_owned();
        }
        if parts.len() <= n {
            return path.to_owned();
        }
        parts[parts.len() - n..].join("/")
    }
}

/// Expands Zsh/OMZ color variable references and Zsh `%` prompt escapes + conditionals.
pub fn render_zsh_prompt(template: &str, ctx: &PromptContext) -> String {
    let pre = expand_omz_color_vars(template);
    render_percent_escapes(&pre, ctx)
}

/// Core `%` escape expansion pass (supports recursion for `%(X.t.f)` branches).
pub fn render_percent_escapes(template: &str, ctx: &PromptContext) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 32);
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'%' {
            let ch = template[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            out.push('%');
            break;
        }
        let num_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let num_arg: Option<usize> = if i > num_start {
            template[num_start..i].parse().ok()
        } else {
            None
        };
        if i >= bytes.len() {
            break;
        }

        match bytes[i] {
            b'%' => {
                out.push('%');
                i += 1;
            }
            b'{' => {
                i += 1;
                if let Some(end_rel) = template[i..].find("%}") {
                    out.push_str(&template[i..i + end_rel]);
                    i += end_rel + 2;
                }
            }
            b'(' => {
                if let Some((rendered, next_i)) = parse_conditional(template, i + 1, num_arg, ctx) {
                    out.push_str(&rendered);
                    i = next_i;
                } else {
                    out.push_str("%(");
                    i += 1;
                }
            }
            b'n' => {
                out.push_str(&ctx.user);
                i += 1;
            }
            b'm' => {
                out.push_str(ctx.short_host());
                i += 1;
            }
            b'M' => {
                out.push_str(&ctx.hostname);
                i += 1;
            }
            b'~' => {
                let p = ctx.tilde_cwd();
                out.push_str(&PromptContext::tail_components(&p, num_arg.unwrap_or(0)));
                i += 1;
            }
            b'd' | b'/' => {
                out.push_str(&PromptContext::tail_components(
                    &ctx.cwd,
                    num_arg.unwrap_or(0),
                ));
                i += 1;
            }
            b'c' | b'.' => {
                let p = ctx.tilde_cwd();
                out.push_str(&PromptContext::tail_components(&p, num_arg.unwrap_or(1)));
                i += 1;
            }
            b'C' => {
                out.push_str(&PromptContext::tail_components(
                    &ctx.cwd,
                    num_arg.unwrap_or(1),
                ));
                i += 1;
            }
            b'*' => {
                let t = ctx.local_time();
                out.push_str(&format!("{:02}:{:02}:{:02}", t.hour, t.min, t.sec));
                i += 1;
            }
            b'T' => {
                let t = ctx.local_time();
                out.push_str(&format!("{:02}:{:02}", t.hour, t.min));
                i += 1;
            }
            b't' | b'@' => {
                let t = ctx.local_time();
                let (h12, ampm) = match t.hour {
                    0 => (12, "AM"),
                    1..=11 => (t.hour, "AM"),
                    12 => (12, "PM"),
                    h => (h - 12, "PM"),
                };
                out.push_str(&format!("{h12}:{:02}{ampm}", t.min));
                i += 1;
            }
            b'D' => {
                i += 1;
                let t = ctx.local_time();
                if i < bytes.len() && bytes[i] == b'{' {
                    if let Some(close) = template[i + 1..].find('}') {
                        out.push_str(&format_date(&template[i + 1..i + 1 + close], t));
                        i += close + 2;
                    }
                } else {
                    out.push_str(&format!("{:02}-{:02}-{:02}", t.year % 100, t.mon, t.day));
                }
            }
            b'?' => {
                out.push_str(&ctx.last_status.to_string());
                i += 1;
            }
            b'#' => {
                out.push(if ctx.is_root { '#' } else { '%' });
                i += 1;
            }
            b'j' => {
                out.push_str(&ctx.job_count.to_string());
                i += 1;
            }
            b'!' | b'h' => {
                out.push_str(&ctx.history_num.to_string());
                i += 1;
            }
            b'B' => {
                out.push_str("\x1b[1m");
                i += 1;
            }
            b'b' => {
                out.push_str("\x1b[22m");
                i += 1;
            }
            b'U' => {
                out.push_str("\x1b[4m");
                i += 1;
            }
            b'u' => {
                out.push_str("\x1b[24m");
                i += 1;
            }
            b'S' => {
                out.push_str("\x1b[7m");
                i += 1;
            }
            b's' => {
                out.push_str("\x1b[27m");
                i += 1;
            }
            b'F' | b'K' => {
                let is_bg = bytes[i] == b'K';
                i += 1;
                if i < bytes.len() && bytes[i] == b'{' {
                    if let Some(close) = template[i + 1..].find('}') {
                        if let Some(code) =
                            ansi_color_code(&template[i + 1..i + 1 + close], is_bg, false)
                        {
                            out.push_str(&code);
                        }
                        i += close + 2;
                    }
                }
            }
            b'f' => {
                out.push_str("\x1b[39m");
                i += 1;
            }
            b'k' => {
                out.push_str("\x1b[49m");
                i += 1;
            }
            other => {
                out.push('%');
                out.push(other as char);
                i += 1;
            }
        }
    }
    out
}

fn parse_conditional(
    template: &str,
    start: usize,
    leading_num: Option<usize>,
    ctx: &PromptContext,
) -> Option<(String, usize)> {
    let bytes = template.as_bytes();
    let mut i = start;
    let num_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let n = if i > num_start {
        template[num_start..i].parse::<i32>().ok()
    } else {
        leading_num.map(|v| v as i32)
    };
    let cond_ch = *bytes.get(i)? as char;
    i += 1;
    let delim = *bytes.get(i)?;
    i += 1;

    let true_start = i;
    let delim_pos = scan_cond(bytes, i, Some(delim))?;
    let false_start = delim_pos + 1;
    let close_pos = scan_cond(bytes, false_start, None)?;

    let cond_ok = match cond_ch {
        '?' => ctx.last_status == n.unwrap_or(0),
        '#' | '!' => ctx.is_root,
        'j' => (ctx.job_count as i32) >= n.unwrap_or(1),
        'L' => ctx.shlvl >= n.unwrap_or(1),
        _ => false,
    };
    let chosen = if cond_ok {
        &template[true_start..delim_pos]
    } else {
        &template[false_start..close_pos]
    };
    Some((render_percent_escapes(chosen, ctx), close_pos + 1))
}

fn scan_cond(bytes: &[u8], mut i: usize, target_delim: Option<u8>) -> Option<usize> {
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'(' {
                depth += 1;
                i += 2;
                continue;
            }
            if bytes[i + 1] == b'{' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'%' && bytes[i + 1] == b'}') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            i += 2;
            continue;
        }
        if let Some(d) = target_delim {
            if bytes[i] == b')' && depth > 0 {
                depth -= 1;
            } else if bytes[i] == d && depth == 0 {
                return Some(i);
            }
        } else if bytes[i] == b')' {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
        i += 1;
    }
    None
}
