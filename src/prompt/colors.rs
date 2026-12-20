//! Zsh/OMZ color variable expansion (`$fg[...]`, `$bg[...]`, `$terminfo[bold]`,
//! `$reset_color`), ANSI color formatting, and `%D{...}` local date formatting.

/// Broken-down local wall-clock timestamp.
#[derive(Debug, Clone, Copy)]
pub struct LocalTime {
    pub year: i32,
    pub mon: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
}

/// Expands `$fg[...]`, `$fg_bold[...]`, `$bg[...]`, `$terminfo[bold]`, `$reset_color`.
pub fn expand_omz_color_vars(input: &str) -> String {
    if !input.contains('$') {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len() + 16);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'$' {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let rest = &input[i + 1..];
        let (inner, consumed) = if let Some(after_brace) = rest.strip_prefix('{') {
            if let Some(close) = after_brace.find('}') {
                (&after_brace[..close], close + 3)
            } else {
                out.push('$');
                i += 1;
                continue;
            }
        } else {
            let end = scan_var_token_len(rest);
            (&rest[..end], end + 1)
        };
        if let Some(ansi) = lookup_omz_var(inner) {
            out.push_str(&ansi);
            i += consumed;
        } else {
            out.push('$');
            i += 1;
        }
    }
    out
}

fn scan_var_token_len(s: &str) -> usize {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    if i < b.len() && b[i] == b'[' {
        if let Some(close) = s[i..].find(']') {
            return i + close + 1;
        }
    }
    i
}

fn lookup_omz_var(expr: &str) -> Option<String> {
    if expr == "reset_color" || expr == "terminfo[sgr0]" {
        return Some("\x1b[00m".to_owned());
    }
    if expr == "terminfo[bold]" {
        return Some("\x1b[1m".to_owned());
    }
    if let Some(color) = expr.strip_prefix("fg[").and_then(|s| s.strip_suffix(']')) {
        return ansi_color_code(color, false, false);
    }
    if let Some(color) = expr
        .strip_prefix("fg_bold[")
        .and_then(|s| s.strip_suffix(']'))
    {
        return ansi_color_code(color, false, true);
    }
    if let Some(color) = expr
        .strip_prefix("fg_no_bold[")
        .and_then(|s| s.strip_suffix(']'))
    {
        return ansi_color_code(color, false, false);
    }
    if let Some(color) = expr.strip_prefix("bg[").and_then(|s| s.strip_suffix(']')) {
        return ansi_color_code(color, true, false);
    }
    if let Some(color) = expr
        .strip_prefix("bg_bold[")
        .and_then(|s| s.strip_suffix(']'))
    {
        return ansi_color_code(color, true, true);
    }
    None
}

/// Converts a Zsh color name, 256-color index, or `#rrggbb` hex string into ANSI SGR.
pub fn ansi_color_code(name: &str, is_bg: bool, bold: bool) -> Option<String> {
    let t = name.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let p = if is_bg { 48 } else { 38 };
            return Some(if bold {
                format!("\x1b[1;{p};2;{r};{g};{b}m")
            } else {
                format!("\x1b[{p};2;{r};{g};{b}m")
            });
        }
    }
    if let Ok(n) = t.parse::<u8>() {
        let p = if is_bg { 48 } else { 38 };
        return Some(if bold {
            format!("\x1b[1;{p};5;{n}m")
        } else {
            format!("\x1b[{p};5;{n}m")
        });
    }
    let base: u8 = match t {
        "black" => 30,
        "red" => 31,
        "green" => 32,
        "yellow" => 33,
        "blue" => 34,
        "magenta" => 35,
        "cyan" => 36,
        "white" => 37,
        "default" => 39,
        _ => return None,
    };
    let c = if is_bg { base + 10 } else { base };
    Some(if bold {
        format!("\x1b[1;{c}m")
    } else {
        format!("\x1b[{c}m")
    })
}

/// Formats `%D{fmt}` date/time specifiers using local wall-clock fields.
pub fn format_date(fmt: &str, t: LocalTime) -> String {
    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('Y') => out.push_str(&format!("{:04}", t.year)),
                Some('y') => out.push_str(&format!("{:02}", t.year % 100)),
                Some('m') => out.push_str(&format!("{:02}", t.mon)),
                Some('d') => out.push_str(&format!("{:02}", t.day)),
                Some('H') => out.push_str(&format!("{:02}", t.hour)),
                Some('M') => out.push_str(&format!("{:02}", t.min)),
                Some('S') => out.push_str(&format!("{:02}", t.sec)),
                Some('K') => out.push_str(&format!("{}", t.hour)),
                Some('%') => out.push('%'),
                Some(x) => {
                    out.push('%');
                    out.push(x);
                }
                None => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    out
}
