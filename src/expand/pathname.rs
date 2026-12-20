//! Filesystem pathname expansion (globbing: `*`, `?`, `[...]`, `**` globstar, `nullglob`, `dotglob`, `failglob`).

use std::fs;
use std::path::Path;

use crate::expand::glob::glob_match;
use crate::state::options::ShellOptions;

/// Expands a pathname glob pattern (with escaped literal characters) against the filesystem.
pub fn expand_pathname(pattern: &str, opts: &ShellOptions) -> Result<Vec<String>, String> {
    if opts.noglob || !has_unescaped_glob_meta(pattern, opts.extglob) {
        return Ok(vec![unescape_glob_literal(pattern)]);
    }

    let absolute = pattern.starts_with('/');
    let trailing_slash = pattern.ends_with('/') && pattern.len() > 1;
    let segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();

    let mut matches = Vec::new();
    let base_dir = if absolute { "/" } else { "." };
    walk_glob(base_dir, "", absolute, &segments, opts, &mut matches);
    matches.sort();
    matches.dedup();

    if trailing_slash {
        matches.retain(|m| Path::new(m).is_dir());
        for m in &mut matches {
            if !m.ends_with('/') {
                m.push('/');
            }
        }
    }

    if matches.is_empty() {
        if opts.failglob {
            return Err(format!("no match: {}", unescape_glob_literal(pattern)));
        }
        if opts.nullglob {
            return Ok(Vec::new());
        }
        return Ok(vec![unescape_glob_literal(pattern)]);
    }
    Ok(matches)
}

fn walk_glob(
    fs_dir: &str,
    display_prefix: &str,
    absolute: bool,
    segments: &[&str],
    opts: &ShellOptions,
    out: &mut Vec<String>,
) {
    if segments.is_empty() {
        if !display_prefix.is_empty() {
            out.push(display_prefix.to_owned());
        }
        return;
    }

    let seg = segments[0];
    let rest = &segments[1..];

    if opts.globstar && seg == "**" {
        walk_glob(fs_dir, display_prefix, absolute, rest, opts, out);
        if let Ok(entries) = fs::read_dir(fs_dir) {
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') && !opts.dotglob {
                    continue;
                }
                if ent.path().is_dir() {
                    let next_fs = join_fs(fs_dir, &name);
                    let next_disp = join_display(display_prefix, &name, absolute);
                    walk_glob(&next_fs, &next_disp, absolute, segments, opts, out);
                }
            }
        }
        return;
    }

    if !has_unescaped_glob_meta(seg, opts.extglob) {
        let lit = unescape_glob_literal(seg);
        let next_fs = join_fs(fs_dir, &lit);
        if Path::new(&next_fs).symlink_metadata().is_ok() {
            let next_disp = join_display(display_prefix, &lit, absolute);
            walk_glob(&next_fs, &next_disp, absolute, rest, opts, out);
        }
        return;
    }

    let match_dot = opts.dotglob || seg.starts_with('.') || seg.starts_with("\\.");
    if let Ok(entries) = fs::read_dir(fs_dir) {
        for ent in entries.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && !match_dot {
                continue;
            }
            if glob_match(seg, &name, opts.nocaseglob, opts.extglob) {
                let next_fs = join_fs(fs_dir, &name);
                let next_disp = join_display(display_prefix, &name, absolute);
                if rest.is_empty() {
                    out.push(next_disp);
                } else if ent.path().is_dir() {
                    walk_glob(&next_fs, &next_disp, absolute, rest, opts, out);
                }
            }
        }
    }
}

fn join_fs(dir: &str, name: &str) -> String {
    if dir == "." {
        name.to_owned()
    } else if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn join_display(prefix: &str, name: &str, absolute: bool) -> String {
    if prefix.is_empty() {
        if absolute {
            format!("/{name}")
        } else {
            name.to_owned()
        }
    } else {
        format!("{prefix}/{name}")
    }
}

pub fn has_unescaped_glob_meta(s: &str, extglob: bool) -> bool {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
            continue;
        }
        if matches!(c, '*' | '?' | '[') {
            return true;
        }
        if extglob && matches!(c, '@' | '!' | '+' | '?' | '*') && chars.peek() == Some(&'(') {
            return true;
        }
    }
    false
}

pub fn escape_glob_chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub fn unescape_glob_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}
