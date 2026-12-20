//! Wave 2 TODO 09-1 tests: 13 built-in zero-fork themes, multi-line `.zsh-theme` parser,
//! real Oh-My-Zsh theme directory smoke coverage, `PROMPT_COMMAND` (scalar + array) & `precmd`
//! hooks, and live `ZSH_THEME` / `PS1` hot switching.

use std::path::Path;
use std::time::Instant;

use orsh::exec::eval_str;
use orsh::jobs::JobTable;
use orsh::prompt::escape::PromptContext;
use orsh::prompt::git::{VcsInfo, VcsKind};
use orsh::prompt::themes::{render_theme, try_load_zsh_theme};
use orsh::prompt::zsh_theme_loader::{parse_theme_assignments, render_zsh_theme_source};
use orsh::prompt::PromptEngine;
use orsh::repl::run_prompt_hooks;
use orsh::state::ShellState;

fn make_ctx(dirty: bool, last_status: i32) -> PromptContext {
    PromptContext {
        user: "alice".to_owned(),
        hostname: "devbox.local".to_owned(),
        cwd: "/home/alice/projects/orsh".to_owned(),
        home: "/home/alice".to_owned(),
        last_status,
        is_root: false,
        job_count: 1,
        shlvl: 2,
        history_num: 42,
        virtualenv: Some("/home/alice/.venv".to_owned()),
        vcs: Some(VcsInfo {
            kind: VcsKind::Git,
            branch: "main".to_owned(),
            dirty,
            hide_dirty: false,
            action: None,
        }),
        fixed_time: Some((14, 30, 5, 2026, 12, 20)),
    }
}

#[test]
fn all_thirteen_builtin_themes_render_fast_and_complete() {
    let themes = [
        "ys",
        "robbyrussell",
        "agnoster",
        "af-magic",
        "bira",
        "eastwood",
        "clean",
        "avit",
        "dst",
        "rkj-repos",
        "gentoo",
        "simple",
        "minimal",
    ];
    let clean_ctx = make_ctx(false, 0);
    let dirty_err_ctx = make_ctx(true, 1);

    let t0 = Instant::now();
    for _ in 0..20 {
        for name in themes {
            let p1 = render_theme(name, &clean_ctx, None);
            let p2 = render_theme(name, &dirty_err_ctx, None);
            assert!(!p1.left.is_empty(), "theme {name} clean prompt empty");
            assert!(!p2.left.is_empty(), "theme {name} dirty prompt empty");
        }
    }
    let avg_us = t0.elapsed().as_micros() as f64 / (20.0 * 2.0 * themes.len() as f64);
    assert!(
        avg_us < 500.0,
        "built-in themes should render in < 0.5 ms, got {avg_us:.1} us"
    );

    // Spot-check key visual elements of each newly added built-in theme.
    let avit = render_theme("avit", &dirty_err_ctx, None);
    assert!(avit.left.contains("main") && avit.left.contains("▶"));
    assert!(avit.right.contains("⍉"));

    let dst = render_theme("dst", &clean_ctx, None);
    assert!(dst.left.contains("alice") && dst.left.contains("main"));
    assert!(dst.right.contains("14:30:05"));

    let dst_err = render_theme("dst", &dirty_err_ctx, None);
    assert!(dst_err.left.contains("FAIL") && dst_err.left.contains('!'));

    let rkj = render_theme("rkj-repos", &dirty_err_ctx, None);
    assert!(rkj.left.contains("alice@devbox") && rkj.left.contains("14:30:05"));
    assert!(rkj.left.contains("main") && rkj.left.contains("[1]"));

    let gentoo = render_theme("gentoo", &clean_ctx, None);
    assert!(gentoo.left.contains("alice@devbox") && gentoo.left.contains("main"));

    let simple = render_theme("simple", &dirty_err_ctx, None);
    assert!(simple.left.contains("projects/orsh") && simple.left.contains("main"));

    let minimal = render_theme("minimal", &clean_ctx, None);
    assert!(minimal.left.contains("projects/orsh") && minimal.left.contains("main"));
    assert!(minimal.left.contains('»'));
}

#[test]
fn root_prompt_indicators_across_builtin_themes() {
    let mut ctx = make_ctx(false, 0);
    ctx.is_root = true;
    ctx.user = "root".to_owned();
    assert!(render_theme("dst", &ctx, None).left.contains('#'));
    assert!(render_theme("gentoo", &ctx, None).left.contains('#'));
    assert!(render_theme("rkj-repos", &ctx, None).left.contains('#'));
    assert!(render_theme("avit", &ctx, None).left.contains("\x1b[31m▶"));
}

#[test]
fn vcs_info_and_parse_git_dirty_substitutions() {
    let src = r#"
ZSH_THEME_GIT_PROMPT_PREFIX="["
ZSH_THEME_GIT_PROMPT_SUFFIX="]"
ZSH_THEME_GIT_PROMPT_DIRTY="+"
ZSH_THEME_GIT_PROMPT_CLEAN="-"
PROMPT='%n ${vcs_info_msg_0_} $(parse_git_dirty) $(prompt_char) '
"#;
    let clean = render_zsh_theme_source(src, &make_ctx(false, 0)).unwrap();
    assert!(clean.left.contains("[main-]"));
    assert!(clean.left.contains(" - "));
    assert!(clean.left.ends_with("$ "));

    let mut root_dirty = make_ctx(true, 1);
    root_dirty.is_root = true;
    let dirty = render_zsh_theme_source(src, &root_dirty).unwrap();
    assert!(dirty.left.contains("[main+]"));
    assert!(dirty.left.contains(" + "));
    assert!(dirty.left.ends_with("# "));
}

#[test]
fn multiline_zsh_theme_parser_handles_continuations_appends_and_functions() {
    let src = r#"
# Example multi-line OMZ theme
local ret_status="%(?:%{$fg_bold[green]%}➜ :%{$fg_bold[red]%}➜ )"
typeset -g user_host="%{$fg[cyan]%}%n@%m%{$reset_color%}"
ZSH_THEME_GIT_PROMPT_PREFIX=" git:("
ZSH_THEME_GIT_PROMPT_SUFFIX=")"
ZSH_THEME_GIT_PROMPT_DIRTY=" ✗"
ZSH_THEME_GIT_PROMPT_CLEAN=" ✔"

function helper_fn() {
  PROMPT="should_not_override_outer_prompt"
}

PROMPT="${user_host} \
%{$fg[yellow]%}%~%{$reset_color%}"
PROMPT+='$(git_prompt_info)'
PROMPT+="
${ret_status}\$(prompt_char) "
RPROMPT='[%*]'
"#;
    let vars = parse_theme_assignments(src);
    assert!(
        !vars
            .get("PROMPT")
            .unwrap_or(&String::new())
            .contains("should_not_override"),
        "function body assignments must be skipped"
    );
    let ctx = make_ctx(true, 0);
    let rendered = render_zsh_theme_source(src, &ctx).expect("should render theme");
    assert!(rendered.left.contains("alice@devbox"));
    assert!(rendered.left.contains("git:(main ✗)"));
    assert!(rendered.left.contains("➜ "));
    assert!(rendered.left.contains('\n'));
    assert!(rendered.right.contains("[14:30:05]"));
    assert!(!rendered.left.contains("$(git_prompt_info)"));
}

#[test]
fn parses_and_renders_real_omz_themes_from_host() {
    let omz_dir = Path::new("/home/m/.oh-my-zsh");
    let themes_dir = omz_dir.join("themes");
    if !themes_dir.is_dir() {
        return;
    }
    let ctx = make_ctx(true, 1);
    let mut loaded_count = 0usize;
    let mut failed_names = Vec::new();
    for entry in std::fs::read_dir(&themes_dir).expect("read themes dir") {
        let path = entry.expect("dir entry").path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(name) = fname.strip_suffix(".zsh-theme") else {
            continue;
        };
        match try_load_zsh_theme(name, &ctx, Some(omz_dir)) {
            Some(rendered) if !rendered.left.trim().is_empty() => {
                assert!(
                    !rendered.left.contains("$(git_prompt_info)"),
                    "unresolved git_prompt_info in theme {name}: {:?}",
                    rendered.left
                );
                assert!(
                    !rendered.left.contains("$(parse_git_dirty)"),
                    "unresolved parse_git_dirty in theme {name}: {:?}",
                    rendered.left
                );
                loaded_count += 1;
            }
            _ => failed_names.push(name.to_owned()),
        }
    }
    assert!(
        loaded_count >= 100,
        "expected >= 100 real OMZ themes to parse & render, got {loaded_count} (failed: {failed_names:?})"
    );
}

fn fresh_state() -> ShellState {
    let mut state = ShellState::from_env("orsh".to_owned(), vec![], true, false);
    state.zsh_theme.clear();
    let _ = state.scopes.unset_var("ZSH_THEME");
    let _ = state.scopes.unset_var("PS1");
    let _ = state.scopes.unset_var("ORSH_PROMPT");
    let _ = state.scopes.unset_var("RPROMPT");
    let _ = state.scopes.unset_var("PROMPT_COMMAND");
    state
}

#[test]
fn prompt_hooks_run_scalar_and_array_prompt_command_and_precmd_preserving_status() {
    let mut state = fresh_state();
    let mut jobs = JobTable::new();

    // 1. Scalar PROMPT_COMMAND
    eval_str(
        "LOG=''; PROMPT_COMMAND='LOG+=\"s1:\"'",
        &mut state,
        &mut jobs,
    );
    state.last_status = 42;
    run_prompt_hooks(&mut state, &mut jobs);
    assert_eq!(state.last_status, 42, "last_status must be preserved");
    assert_eq!(state.get_var_str("LOG").as_deref(), Some("s1:"));

    // 2. Indexed array PROMPT_COMMAND + precmd function
    eval_str(
        "LOG=''; PROMPT_COMMAND=('LOG+=\"a1:\"' '' 'LOG+=\"a2:\"'); precmd() { LOG+='precmd'; return 7; }",
        &mut state,
        &mut jobs,
    );
    state.last_status = 13;
    run_prompt_hooks(&mut state, &mut jobs);
    assert_eq!(
        state.last_status, 13,
        "last_status must survive failing precmd"
    );
    assert_eq!(state.get_var_str("LOG").as_deref(), Some("a1:a2:precmd"));
}

#[test]
fn live_zsh_theme_and_ps1_hot_switching() {
    let mut state = fresh_state();
    let mut jobs = JobTable::new();
    let mut engine = PromptEngine::new();
    let _ = state.set_var("USER", "bob".to_owned());
    let _ = state.set_var("HOSTNAME", "workstation".to_owned());
    let _ = state.set_var("HOME", "/home/bob".to_owned());
    let _ = state.set_var("PWD", "/home/bob/code".to_owned());

    // Default -> ys
    let p_default = engine.render(&state, &jobs, 1);
    assert!(p_default.left.contains("bob") && p_default.left.contains("in "));

    // Switch live to gentoo
    eval_str("ZSH_THEME=gentoo", &mut state, &mut jobs);
    let p_gentoo = engine.render(&state, &jobs, 2);
    assert!(p_gentoo.left.contains("bob@workstation"));
    assert_ne!(p_gentoo.left, p_default.left);

    // Unset ZSH_THEME and configure Bash PS1 + RPROMPT
    eval_str(
        r#"unset ZSH_THEME; PS1='[\u@\h:\W]\$ '; RPROMPT='[%n]'"#,
        &mut state,
        &mut jobs,
    );
    let p_ps1 = engine.render(&state, &jobs, 3);
    assert_eq!(p_ps1.left, "[bob@workstation:code]$ ");
    assert_eq!(p_ps1.right, "[bob]");

    // ORSH_PROMPT override takes highest precedence
    eval_str("ORSH_PROMPT='%n@%m> '", &mut state, &mut jobs);
    let p_custom = engine.render(&state, &jobs, 4);
    assert_eq!(p_custom.left, "bob@workstation> ");
    eval_str("unset ORSH_PROMPT RPROMPT", &mut state, &mut jobs);

    // Switch live back to avit
    eval_str("ZSH_THEME=avit", &mut state, &mut jobs);
    let p_avit = engine.render(&state, &jobs, 5);
    assert!(p_avit.left.contains('▶'));

    // Unset both -> back to ys
    eval_str("unset ZSH_THEME PS1", &mut state, &mut jobs);
    let p_back = engine.render(&state, &jobs, 6);
    assert!(p_back.left.contains("in "));
}

#[test]
fn parses_quoted_backslash_and_multiline_single_quotes() {
    let src = "PROMPT='%n\n%~ '\nRPROMPT='%?'";
    let rendered = render_zsh_theme_source(src, &make_ctx(false, 9)).unwrap();
    assert_eq!(rendered.left, "alice\n~/projects/orsh ");
    assert_eq!(rendered.right, "9");
}

#[test]
fn non_builtin_real_omz_themes_render_via_render_theme() {
    let omz_dir = Path::new("/home/m/.oh-my-zsh");
    if !omz_dir.join("themes").is_dir() {
        return;
    }
    let ctx = make_ctx(false, 0);
    for name in [
        "bureau", "cloud", "crunch", "dallas", "amuse", "candy", "arrow", "dieter",
    ] {
        let p = render_theme(name, &ctx, Some(omz_dir));
        assert!(!p.left.trim().is_empty(), "OMZ theme {name} rendered empty");
    }
}

#[test]
fn prompt_hooks_empty_and_unset_are_safe_noops() {
    let mut state = fresh_state();
    let mut jobs = JobTable::new();
    state.last_status = 77;
    run_prompt_hooks(&mut state, &mut jobs);
    assert_eq!(state.last_status, 77);
}
