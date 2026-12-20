//! Programmable Bash `complete` integration for `CompletionEngine`.
//!
//! Executes registered `-W`, `-A`, `-f/-d/-c/...`, `-G`, and `-F func` specs (populating
//! `COMP_WORDS`, `COMP_CWORD`, `COMP_LINE`, `COMP_POINT` and collecting `COMPREPLY[@]`).

use std::path::Path;

use crate::builtins::complete_cmd::CompSpec;
use crate::complete::compgen::generate_static_from_spec;
use crate::complete::path_cache::PathExecCache;
use crate::complete::providers::{filter_and_rank, Candidate, CandidateKind, TokenContext};
use crate::complete::tools::complete_paths;
use crate::exec::eval_str_flow;
use crate::expand::split::shell_quote;
use crate::jobs::JobTable;
use crate::state::var::VarValue;
use crate::state::ShellState;

/// Looks up a command's registered `CompSpec` (falling back to `-D` default).
fn lookup_spec(cmd_raw: &str, state: &ShellState) -> Option<CompSpec> {
    if state.options.extra_shopts.get("progcomp").copied() == Some(false) {
        return None;
    }
    let base = Path::new(cmd_raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd_raw);
    state
        .completions
        .get(cmd_raw)
        .or_else(|| state.completions.get(base))
        .or(state.default_completion.as_ref())
        .cloned()
}

/// Evaluates static programmable completion specs (`-W`, `-A`, `-f/-d/-c`, `-G`) without mutating state.
pub fn complete_programmable_static(
    ctx: &TokenContext<'_>,
    state: &ShellState,
    path_cache: &mut PathExecCache,
) -> Option<Vec<Candidate>> {
    let cmd_raw = ctx.cmd?;
    let spec = lookup_spec(cmd_raw, state)?;
    if spec.function.is_some()
        && spec.wordlist.is_none()
        && spec.actions.is_empty()
        && spec.short_flags.is_empty()
    {
        return None;
    }
    let words = generate_static_from_spec(&spec, ctx.token, state, path_cache);
    finish_progcomp_candidates(words, &spec, ctx.token, state)
}

/// Evaluates full programmable completion specs including `-F func` (`COMP_*` + `COMPREPLY`).
pub fn complete_programmable_mut(
    ctx: &TokenContext<'_>,
    line: &str,
    cursor: usize,
    state: &mut ShellState,
    jobs: &mut JobTable,
    path_cache: &mut PathExecCache,
) -> Option<Vec<Candidate>> {
    let cmd_raw = ctx.cmd?;
    let spec = lookup_spec(cmd_raw, state)?;
    let mut raw_words = Vec::new();

    if let Some(fn_name) = &spec.function {
        if state.functions.contains_key(fn_name) {
            let mut comp_words: Vec<(Option<usize>, String)> = Vec::new();
            comp_words.push((None, cmd_raw.to_owned()));
            for a in &ctx.prev_args {
                comp_words.push((None, (*a).to_owned()));
            }
            comp_words.push((None, ctx.token.to_owned()));
            let cword = comp_words.len().saturating_sub(1);

            let saved_status = state.last_status;
            let _ = state
                .scopes
                .set_indexed_array("COMP_WORDS", comp_words, false, false);
            let _ = state.set_var("COMP_CWORD", cword.to_string());
            let _ = state.set_var("COMP_LINE", line.to_owned());
            let _ = state.set_var("COMP_POINT", cursor.to_string());
            let _ = state.scopes.unset_var("COMPREPLY");

            let prev = ctx.prev_args.last().copied().unwrap_or(cmd_raw);
            let call = format!(
                "{fn_name} {} {} {}",
                shell_quote(cmd_raw),
                shell_quote(ctx.token),
                shell_quote(prev)
            );
            let _ = eval_str_flow(&call, state, jobs);
            state.last_status = saved_status;

            if let Some(entry) = state.scopes.get("COMPREPLY") {
                let pref = spec.prefix.as_deref().unwrap_or("");
                let suff = spec.suffix.as_deref().unwrap_or("");
                match &entry.value {
                    VarValue::Indexed(map) => {
                        for v in map.values() {
                            raw_words.push(format!("{pref}{v}{suff}"));
                        }
                    }
                    VarValue::Scalar(s) if !s.is_empty() => {
                        raw_words.push(format!("{pref}{s}{suff}"));
                    }
                    _ => {}
                }
            }
        }
    }

    let static_words = generate_static_from_spec(&spec, ctx.token, state, path_cache);
    raw_words.extend(static_words);
    finish_progcomp_candidates(raw_words, &spec, ctx.token, state)
}

fn finish_progcomp_candidates(
    raw_words: Vec<String>,
    spec: &CompSpec,
    token: &str,
    state: &ShellState,
) -> Option<Vec<Candidate>> {
    let nospace = spec.has_option("nospace");
    let nosort = spec.has_option("nosort");
    let mut cands: Vec<Candidate> = raw_words
        .into_iter()
        .map(|w| {
            let is_dir = w.ends_with('/');
            Candidate {
                display: w.clone(),
                value: w,
                desc: None,
                kind: if is_dir {
                    CandidateKind::Dir
                } else {
                    CandidateKind::Command
                },
                append_space: !nospace && !is_dir,
            }
        })
        .collect();

    if !nosort {
        cands = filter_and_rank(cands.into_iter(), token);
    }

    let cwd = state
        .get_var_str("PWD")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_owned());
    let home = state.get_var_str("HOME");

    if spec.has_option("plusdirs") {
        cands.extend(complete_paths(
            token,
            Path::new(&cwd),
            home.as_deref(),
            true,
        ));
    }

    if cands.is_empty() {
        if spec.has_option("dirnames") {
            return Some(complete_paths(
                token,
                Path::new(&cwd),
                home.as_deref(),
                true,
            ));
        }
        if spec.has_option("default") || spec.has_option("bashdefault") {
            return None;
        }
    }
    Some(cands)
}
