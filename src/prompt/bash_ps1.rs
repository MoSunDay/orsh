//! Native Bash `$PS1` prompt escape renderer (`\u`, `\h`, `\H`, `\w`, `\W`, `\$`,
//! `\t`, `\T`, `\@`, `\A`, `\n`, `\r`, `\e`, `\033`, `\[...\]`, `\\`, `\!`, `\#`, `\j`, `\s`).

use crate::prompt::escape::PromptContext;

/// Renders a Bash-protocol `$PS1` / `$PS2` prompt template using `PromptContext`.
pub fn render_bash_ps1(template: &str, ctx: &PromptContext) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 32);
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'\\' {
            let ch = template[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            out.push('\\');
            break;
        }
        match bytes[i] {
            b'u' => {
                out.push_str(&ctx.user);
                i += 1;
            }
            b'h' => {
                out.push_str(ctx.short_host());
                i += 1;
            }
            b'H' => {
                out.push_str(&ctx.hostname);
                i += 1;
            }
            b'w' => {
                out.push_str(&ctx.tilde_cwd());
                i += 1;
            }
            b'W' => {
                let tilde = ctx.tilde_cwd();
                out.push_str(&PromptContext::tail_components(&tilde, 1));
                i += 1;
            }
            b'$' => {
                out.push(if ctx.is_root { '#' } else { '$' });
                i += 1;
            }
            b's' => {
                out.push_str("orsh");
                i += 1;
            }
            b'v' => {
                out.push_str("5.2");
                i += 1;
            }
            b'V' => {
                out.push_str("5.2.21");
                i += 1;
            }
            b'j' => {
                out.push_str(&ctx.job_count.to_string());
                i += 1;
            }
            b'!' | b'#' => {
                out.push_str(&ctx.history_num.to_string());
                i += 1;
            }
            b't' => {
                let t = ctx.local_time();
                out.push_str(&format!("{:02}:{:02}:{:02}", t.hour, t.min, t.sec));
                i += 1;
            }
            b'T' => {
                let t = ctx.local_time();
                let h12 = if t.hour.is_multiple_of(12) {
                    12
                } else {
                    t.hour % 12
                };
                out.push_str(&format!("{:02}:{:02}:{:02}", h12, t.min, t.sec));
                i += 1;
            }
            b'A' => {
                let t = ctx.local_time();
                out.push_str(&format!("{:02}:{:02}", t.hour, t.min));
                i += 1;
            }
            b'@' => {
                let t = ctx.local_time();
                let (h12, ampm) = match t.hour {
                    0 => (12, "AM"),
                    1..=11 => (t.hour, "AM"),
                    12 => (12, "PM"),
                    h => (h - 12, "PM"),
                };
                out.push_str(&format!("{:02}:{:02} {ampm}", h12, t.min));
                i += 1;
            }
            b'd' => {
                let t = ctx.local_time();
                out.push_str(&format!("{:04}-{:02}-{:02}", t.year, t.mon, t.day));
                i += 1;
            }
            b'n' => {
                out.push('\n');
                i += 1;
            }
            b'r' => {
                out.push('\r');
                i += 1;
            }
            b'e' => {
                out.push('\x1b');
                i += 1;
            }
            b'a' => {
                out.push('\x07');
                i += 1;
            }
            b'[' | b']' => {
                // Non-printing sequence markers (invisible width handled by ANSI stripper).
                i += 1;
            }
            b'\\' => {
                out.push('\\');
                i += 1;
            }
            b'0'..=b'7' => {
                let start = i;
                let mut count = 0;
                while i < bytes.len() && count < 3 && (b'0'..=b'7').contains(&bytes[i]) {
                    i += 1;
                    count += 1;
                }
                if let Ok(val) = u8::from_str_radix(&template[start..i], 8) {
                    out.push(val as char);
                }
            }
            other => {
                out.push('\\');
                out.push(other as char);
                i += 1;
            }
        }
    }
    out
}

/// Returns true if `ps1` looks like a Bash prompt escape string (contains `\u`, `\w`, `\$`, etc.).
pub fn looks_like_bash_ps1(ps1: &str) -> bool {
    let bytes = ps1.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\'
            && matches!(
                bytes[i + 1],
                b'u' | b'h' | b'H' | b'w' | b'W' | b'$' | b't' | b'T' | b'A' | b'[' | b'e' | b'0'
            )
        {
            return true;
        }
        i += 1;
    }
    false
}
