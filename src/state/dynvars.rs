//! Dynamic Bash 5.2/5.3 variable helpers (`EPOCHSECONDS`, `EPOCHREALTIME`, `SRANDOM`,
//! `BASH_VERSINFO`, `${var@P}`) and Shellshock-safe `BASH_FUNC_*%%` importer.

use std::io::Read;

use crate::ast::Command;
use crate::jobs::JobTable;
use crate::prompt::bash_ps1::render_bash_ps1;
use crate::prompt::PromptEngine;
use crate::state::scope::ScopeStack;
use crate::state::var::{VarAttrs, VarValue};
use crate::state::ShellState;

/// Initializes Bash 5.2 `BASH_VERSINFO` readonly indexed array.
pub fn init_bash_versinfo(scopes: &mut ScopeStack) {
    let items: Vec<(Option<usize>, String)> =
        ["5", "2", "21", "1", "release", "x86_64-pc-linux-gnu"]
            .into_iter()
            .enumerate()
            .map(|(i, s)| (Some(i), s.to_owned()))
            .collect();
    let _ = scopes.set_indexed_array("BASH_VERSINFO", items, false, false);
    let _ = scopes.declare_var(
        "BASH_VERSINFO",
        None,
        VarAttrs::from_bits(VarAttrs::READONLY),
        VarAttrs::empty(),
        true,
    );
}

/// Returns `$EPOCHSECONDS` (whole seconds since Unix epoch).
pub fn epoch_seconds() -> String {
    let mut tv = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    // SAFETY: Valid `timeval` pointer with NULL timezone passed to `gettimeofday`.
    unsafe {
        libc::gettimeofday(&mut tv, std::ptr::null_mut());
    }
    tv.tv_sec.to_string()
}

/// Returns `$EPOCHREALTIME` (`seconds.microseconds` since Unix epoch).
pub fn epoch_realtime() -> String {
    let mut tv = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    // SAFETY: Valid `timeval` pointer with NULL timezone passed to `gettimeofday`.
    unsafe {
        libc::gettimeofday(&mut tv, std::ptr::null_mut());
    }
    format!("{}.{:06}", tv.tv_sec, tv.tv_usec)
}

/// Returns `$SRANDOM` (32-bit unsigned CSPRNG integer from `getrandom` / `/dev/urandom`).
pub fn srandom_u32() -> String {
    let mut buf = [0u8; 4];
    // SAFETY: `buf` is a valid 4-byte writable buffer passed to Linux `getrandom`.
    let n = unsafe { libc::getrandom(buf.as_mut_ptr().cast(), buf.len(), 0) };
    if n != 4 {
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(&mut buf);
        }
    }
    u32::from_ne_bytes(buf).to_string()
}

/// Renders `${var@P}` prompt escape expansion using the native Bash `$PS1` engine.
pub fn render_prompt_var(template: &str, state: &ShellState) -> String {
    let mut pe = PromptEngine::new();
    let jobs = JobTable::new();
    let ctx = pe.build_context(state, &jobs, 1);
    render_bash_ps1(template, &ctx)
}

/// Applies Bash `${var@OP}` transformation operator (`Q`, `E`, `P`, `U`, `u`, `L`, `A`, `a`, `K`, `k`).
pub fn transform_op(name: &str, val: &str, op: char, state: &ShellState) -> Result<String, String> {
    use crate::expand::split::{decode_ansi_c, shell_quote};
    match op {
        'Q' | 'K' | 'k' => Ok(shell_quote(val)),
        'E' => Ok(decode_ansi_c(val)),
        'P' => Ok(render_prompt_var(val, state)),
        'U' => Ok(val.to_uppercase()),
        'L' => Ok(val.to_lowercase()),
        'u' => {
            let mut chars = val.chars();
            Ok(match chars.next() {
                None => String::new(),
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            })
        }
        'a' => {
            let f = var_flag_chars(name, state);
            Ok(if f == "-" { String::new() } else { f })
        }
        'A' => {
            let f = var_flag_chars(name, state);
            if f == "-" {
                Ok(format!("{name}={}", shell_quote(val)))
            } else {
                Ok(format!("declare -{f} {name}={}", shell_quote(val)))
            }
        }
        _ => Err(format!("{name}: unknown transformation operator `@{op}`")),
    }
}

fn var_flag_chars(name: &str, state: &ShellState) -> String {
    state
        .scopes
        .get(name)
        .map(|e| e.attrs.flag_chars(e.is_indexed(), e.is_assoc()))
        .unwrap_or_else(|| "-".to_owned())
}

/// Formats `VarValue` entries for `${arr[@]@K}` (joined string) or `${arr[@]@k}` (key-value elements).
pub fn format_kv_transform(val: &VarValue, separate_elems: bool) -> Option<Vec<String>> {
    let pairs: Vec<(String, String)> = match val {
        VarValue::Indexed(m) => m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        VarValue::Assoc(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => return None,
    };
    if separate_elems {
        let mut elems = Vec::with_capacity(pairs.len() * 2);
        for (k, v) in pairs {
            elems.push(k);
            elems.push(v);
        }
        Some(elems)
    } else {
        let is_assoc = matches!(val, VarValue::Assoc(_));
        let mut parts = Vec::with_capacity(pairs.len() * 2);
        for (k, v) in pairs {
            if is_assoc {
                parts.push(crate::builtins::vars::declare_quote(&k));
            } else {
                parts.push(k);
            }
            parts.push(crate::builtins::vars::declare_quote(&v));
        }
        Some(vec![parts.join(" ")])
    }
}

/// Formats `epoch_secs` with POSIX `strftime` for Bash `printf '%(fmt)T'`.
pub fn format_printf_time(fmt: &str, raw_arg: &str, start_elapsed_secs: u64) -> String {
    let eff_fmt = if fmt.is_empty() { "%X" } else { fmt };
    let now_secs = unsafe { libc::time(std::ptr::null_mut()) } as i64;
    let secs: libc::time_t = match raw_arg.trim() {
        "" | "-1" => now_secs as libc::time_t,
        "-2" => (now_secs - start_elapsed_secs as i64) as libc::time_t,
        s => s.parse::<i64>().unwrap_or(0) as libc::time_t,
    };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: Valid `time_t` and `tm` pointers passed to thread-safe `localtime_r`.
    unsafe {
        libc::localtime_r(&secs, &mut tm);
    }
    let Ok(c_fmt) = std::ffi::CString::new(eff_fmt) else {
        return String::new();
    };
    let mut buf = vec![0u8; 256];
    // SAFETY: `buf` is a writable 256-byte buffer; `c_fmt` is NUL-terminated; `tm` is initialized.
    let n = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c_fmt.as_ptr(), &tm) };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// Assigns `printf -v target` supporting both scalar variables and `arr[key]` elements.
pub fn assign_printf_target(
    target: &str,
    val: String,
    state: &mut ShellState,
) -> Result<(), String> {
    if let Some((base, rest)) = target.split_once('[') {
        if let Some(sub) = rest.strip_suffix(']') {
            let is_assoc = state.scopes.get(base).is_some_and(|e| e.is_assoc());
            let idx_num = if is_assoc {
                None
            } else {
                Some(crate::arith::eval_arith(sub, state)?)
            };
            return state.scopes.set_array_elem(base, sub, idx_num, val, false);
        }
    }
    state.set_var(target, val)
}

/// Safely parses an exported `BASH_FUNC_<name>%%` value without executing any code
/// (immune to CVE-2014-6271, CVE-2014-7169, CVE-2014-6278, and bash43-030 name injection).
pub fn parse_imported_func(fn_name: &str, raw_val: &str) -> Option<Command> {
    if fn_name.is_empty()
        || fn_name.starts_with('#')
        || fn_name.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | '`'
                        | '$'
                        | ';'
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '='
                        | '/'
                        | '\\'
                        | '{'
                        | '}'
                        | '\0'
                )
        })
        || !crate::parser::cmd::is_valid_func_name(fn_name)
    {
        return None;
    }
    if !(raw_val.starts_with("() ")
        || raw_val.starts_with("()\t")
        || raw_val.starts_with("()\n")
        || raw_val.starts_with("(){"))
    {
        return None;
    }
    let src = format!("{fn_name}{raw_val}");
    let prog = crate::parser::parse_str(&src).ok()?;
    if prog.items.len() != 1 || prog.items[0].background {
        return None;
    }
    let list = &prog.items[0].list;
    if !list.rest.is_empty()
        || list.first.negated
        || list.first.timed
        || list.first.segments.len() != 1
    {
        return None;
    }
    match &list.first.segments[0].command {
        Command::FuncDef(fd) if fd.name == fn_name => Some((*fd.body).clone()),
        _ => None,
    }
}
