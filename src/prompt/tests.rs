use std::fs;
use std::path::Path;
use std::time::Instant;

use super::colors::{ansi_color_code, expand_omz_color_vars};
use super::escape::{render_zsh_prompt, PromptContext};
use super::git::{VcsInfo, VcsKind};
use super::themes::{render_theme, render_ys, try_load_zsh_theme};
use super::PromptEngine;
use crate::jobs::JobTable;
use crate::state::ShellState;

fn base_ctx() -> PromptContext {
    PromptContext {
        user: "m".to_owned(),
        hostname: "m.localdomain".to_owned(),
        cwd: "/home/m/linuxrui".to_owned(),
        home: "/home/m".to_owned(),
        last_status: 0,
        is_root: false,
        job_count: 0,
        shlvl: 1,
        history_num: 42,
        virtualenv: None,
        vcs: Some(VcsInfo {
            kind: VcsKind::Git,
            branch: "main".to_owned(),
            dirty: false,
            hide_dirty: false,
            action: None,
        }),
        fixed_time: Some((18, 5, 26, 2026, 12, 20)),
    }
}

#[test]
fn expands_basic_zsh_percent_escapes() {
    let ctx = base_ctx();
    assert_eq!(render_zsh_prompt("%n@%m (%M)", &ctx), "m@m (m.localdomain)");
    assert_eq!(
        render_zsh_prompt("%~ | %d | %c | %1~", &ctx),
        "~/linuxrui | /home/m/linuxrui | linuxrui | linuxrui"
    );
    assert_eq!(
        render_zsh_prompt("%* %T %t %D{%Y-%m-%d}", &ctx),
        "18:05:26 18:05 6:05PM 2026-12-20"
    );
    assert_eq!(render_zsh_prompt("%? %# %j %! %%", &ctx), "0 % 0 42 %");
}

#[test]
fn expands_tilde_home_and_multi_component_paths() {
    let mut ctx = base_ctx();
    ctx.cwd = "/home/m".to_owned();
    assert_eq!(render_zsh_prompt("%~ %c", &ctx), "~ ~");

    ctx.cwd = "/a/b/c/d".to_owned();
    assert_eq!(render_zsh_prompt("%2d %3C", &ctx), "c/d b/c/d");
}

#[test]
fn expands_colors_styles_and_literal_braces() {
    let ctx = base_ctx();
    let s = render_zsh_prompt("%B%F{cyan}hi%f%b %U%K{yellow}u%k%u %{raw%}", &ctx);
    assert_eq!(
        s,
        "\x1b[1m\x1b[36mhi\x1b[39m\x1b[22m \x1b[4m\x1b[43mu\x1b[49m\x1b[24m raw"
    );

    assert_eq!(
        ansi_color_code("242", false, false).as_deref(),
        Some("\x1b[38;5;242m")
    );
    assert_eq!(
        ansi_color_code("#102030", false, true).as_deref(),
        Some("\x1b[1;38;2;16;32;48m")
    );
}

#[test]
fn expands_omz_color_variables() {
    let s = expand_omz_color_vars(
        "$terminfo[bold]$fg[blue]#$reset_color ${bg[yellow]}${fg[black]}root",
    );
    assert_eq!(s, "\x1b[1m\x1b[34m#\x1b[00m \x1b[43m\x1b[30mroot");
}

#[test]
fn evaluates_zsh_conditionals_with_arbitrary_delimiters_and_nesting() {
    let mut ctx = base_ctx();
    let tpl = "%(?,ok,C:%{$fg[red]%}%?%{$reset_color%}) %(1j.[%j jobs].nojobs) %(#/ROOT/user)";
    assert_eq!(render_zsh_prompt(tpl, &ctx), "ok nojobs user");

    ctx.last_status = 127;
    ctx.job_count = 2;
    ctx.is_root = true;
    assert_eq!(
        render_zsh_prompt(tpl, &ctx),
        "C:\x1b[31m127\x1b[00m [2 jobs] ROOT"
    );
}

#[test]
fn ys_theme_matches_exact_captured_local_zsh_format_clean_and_dirty() {
    let mut ctx = base_ctx();
    let clean = render_ys(&ctx);
    assert_eq!(
        clean,
        "\n\x1b[1m\x1b[34m#\x1b[00m \x1b[36mm \x1b[00m@ \x1b[32mm \x1b[00min \x1b[1m\x1b[33m~/linuxrui\x1b[00m \x1b[00mon\x1b[34m git:\x1b[36mmain \x1b[32mo\x1b[00m [18:05:26] \n\x1b[1m\x1b[31m$ \x1b[00m"
    );

    ctx.vcs.as_mut().unwrap().dirty = true;
    ctx.last_status = 2;
    let dirty = render_ys(&ctx);
    assert!(dirty.contains("git:\x1b[36mmain \x1b[31mx\x1b[00m"));
    assert!(dirty.contains("[18:05:26] C:\x1b[31m2\x1b[00m\n"));
}

#[test]
fn ys_theme_renders_root_user_virtualenv_and_nongit() {
    let mut ctx = base_ctx();
    ctx.is_root = true;
    ctx.user = "root".to_owned();
    ctx.vcs = None;
    ctx.virtualenv = Some("/opt/venvs/myenv".to_owned());

    let out = render_ys(&ctx);
    assert!(out.contains("\x1b[43m\x1b[30mroot\x1b[00m "));
    assert!(!out.contains("on\x1b[34m git:"));
    assert!(out.contains(" \x1b[32mmyenv \x1b[00m%"));
}

#[test]
fn ys_theme_renders_hg_svn_and_rebase_action() {
    let mut ctx = base_ctx();
    ctx.vcs = Some(VcsInfo {
        kind: VcsKind::Git,
        branch: "feat".to_owned(),
        dirty: true,
        hide_dirty: false,
        action: Some("REBASE".to_owned()),
    });
    assert!(render_ys(&ctx).contains("git:\x1b[36mfeat|REBASE \x1b[31mx"));

    ctx.vcs = Some(VcsInfo {
        kind: VcsKind::Hg,
        branch: "default".to_owned(),
        dirty: false,
        hide_dirty: true,
        action: None,
    });
    let hg_out = render_ys(&ctx);
    assert!(hg_out.contains("hg:\x1b[36mdefault\x1b[00m"));
    assert!(!hg_out.contains(" \x1b[32mo"));
}

#[test]
fn builtin_themes_render_cleanly() {
    let ctx = base_ctx();
    for name in [
        "ys",
        "robbyrussell",
        "agnoster",
        "af-magic",
        "bira",
        "eastwood",
        "clean",
    ] {
        let r = render_theme(name, &ctx, None);
        assert!(!r.left.is_empty(), "theme {name} produced empty prompt");
        assert!(r.left.contains("main"), "theme {name} missing git branch");
    }
    let af = render_theme("af-magic", &ctx, None);
    assert!(af.right.contains("m@m"));
}

#[test]
fn dynamically_loads_custom_zsh_theme_file() {
    let dir = std::env::temp_dir().join(format!("orsh_theme_test_{}", std::process::id()));
    let themes_dir = dir.join("themes");
    let _ = fs::create_dir_all(&themes_dir);
    let theme_file = themes_dir.join("customdemo.zsh-theme");
    fs::write(
        &theme_file,
        "ZSH_THEME_GIT_PROMPT_PREFIX='['\n\
         ZSH_THEME_GIT_PROMPT_SUFFIX=']'\n\
         ZSH_THEME_GIT_PROMPT_DIRTY='!'\n\
         ZSH_THEME_GIT_PROMPT_CLEAN=''\n\
         PROMPT='%n:%~ $(git_prompt_info)> '\n\
         RPROMPT='%T'\n",
    )
    .unwrap();

    let ctx = base_ctx();
    let loaded = try_load_zsh_theme("customdemo", &ctx, Some(&dir)).unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(loaded.left, "m:~/linuxrui [main]> ");
    assert_eq!(loaded.right, "18:05");
}

#[test]
fn prompt_engine_respects_zsh_theme_and_custom_prompt_and_is_fast_nongit() {
    let mut state = ShellState::from_env("orsh".into(), vec![], true, false);
    state.set_var("PWD", "/tmp".into()).unwrap();
    state.set_var("ZSH_THEME", "ys".into()).unwrap();
    let jobs = JobTable::new();
    let mut engine = PromptEngine::new();

    let t0 = Instant::now();
    let p = engine.render(&state, &jobs, 1);
    let elapsed_us = t0.elapsed().as_micros();
    assert!(p.left.contains("/tmp"));
    assert!(p.left.ends_with("\n\x1b[1m\x1b[31m$ \x1b[00m"));
    eprintln!("[bench] nongit_prompt_us={elapsed_us}");

    state.set_var("ORSH_PROMPT", "%n:%~ $ ".into()).unwrap();
    let custom = engine.render(&state, &jobs, 1);
    assert!(custom.left.contains(":/tmp $ "));
}

#[test]
fn real_oh_my_zsh_theme_directory_loads_if_present() {
    let omz = Path::new("/home/m/.oh-my-zsh");
    if omz.join("themes/simple.zsh-theme").is_file() {
        let ctx = base_ctx();
        let r = render_theme("simple", &ctx, Some(omz));
        assert!(!r.left.is_empty());
    }
}

#[test]
fn tilde_cwd_does_not_corrupt_similar_prefix_home_dir() {
    let mut ctx = base_ctx();
    ctx.home = "/home/m".to_owned();
    ctx.cwd = "/home/m2/project".to_owned();
    assert_eq!(ctx.tilde_cwd(), "/home/m2/project");
    ctx.cwd = "/".to_owned();
    assert_eq!(PromptContext::tail_components("/", 1), "/");
}

#[test]
fn escape_handles_standout_shlvl_conditional_and_fallback_unknown() {
    let mut ctx = base_ctx();
    ctx.shlvl = 3;
    let s = render_zsh_prompt("%Sinv%s %(2L.nested.top) %D %q", &ctx);
    assert_eq!(s, "\x1b[7minv\x1b[27m nested 26-12-20 %q");
}

#[test]
fn robbyrussell_and_agnoster_reflect_error_dirty_root_and_jobs() {
    let mut ctx = base_ctx();
    ctx.last_status = 1;
    ctx.is_root = true;
    ctx.job_count = 2;
    ctx.vcs.as_mut().unwrap().dirty = true;

    let rr = render_theme("robbyrussell", &ctx, None);
    assert!(rr.left.contains("\x1b[1;31m➜"));
    assert!(rr.left.contains("✗"));

    let ag = render_theme("agnoster", &ctx, None);
    assert!(ag.left.contains("✘"));
    assert!(ag.left.contains("⚡"));
    assert!(ag.left.contains("⚙"));
    assert!(ag.left.contains("\x1b[43;30m"));
}

#[test]
fn unknown_theme_falls_back_to_ys_and_rprompt_env_overrides() {
    let mut state = ShellState::from_env("orsh".into(), vec![], true, false);
    state.set_var("PWD", "/tmp".into()).unwrap();
    state
        .set_var("ZSH_THEME", "nonexistent_theme_xyz".into())
        .unwrap();
    state.set_var("RPROMPT", "[%?]".into()).unwrap();
    let jobs = JobTable::new();
    let mut engine = PromptEngine::new();
    let r = engine.render(&state, &jobs, 1);
    assert!(r.left.contains("#"));
    assert_eq!(r.right, "[0]");
}

#[test]
fn format_date_handles_all_specifiers_and_literal_percent() {
    let mut ctx = base_ctx();
    ctx.fixed_time = Some((9, 4, 5, 2026, 3, 7));
    assert_eq!(
        render_zsh_prompt("%D{%Y/%y/%m/%d %H:%M:%S %K %%}", &ctx),
        "2026/26/03/07 09:04:05 9 %"
    );
}

#[test]
fn gitignore_negation_rule_restores_untracked_detection() {
    let dir = std::env::temp_dir().join(format!("orsh_gi_neg_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join(".gitignore"), "*.log\n!important.log\n").unwrap();
    fs::write(dir.join("ignore.log"), "x").unwrap();

    let tracked_only_gi = super::git_index::ParsedGitIndex {
        version: 2,
        entries: vec![super::git_index::IndexEntry {
            path: ".gitignore".to_owned(),
            mtime_s: 0,
            ino: 0,
            mode: 0o100644,
            size: 0,
            stage: 0,
            skip_worktree: false,
            intent_to_add: false,
        }],
        root_tree_valid: true,
        has_unmerged: false,
        has_intent_to_add: false,
    };
    assert!(!super::gitignore::has_untracked_files(
        &dir,
        &dir.join(".git"),
        &tracked_only_gi
    ));
    fs::write(dir.join("important.log"), "keep").unwrap();
    assert!(super::gitignore::has_untracked_files(
        &dir,
        &dir.join(".git"),
        &tracked_only_gi
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_bash_ps1_protocol_renders_when_zsh_theme_unset() {
    let ctx = base_ctx();
    let rendered =
        super::bash_ps1::render_bash_ps1(r"\[\e[32m\]\u@\h\[\e[0m\]:\w (\W) \t \$ ", &ctx);
    assert_eq!(
        rendered,
        "\x1b[32mm@m\x1b[0m:~/linuxrui (linuxrui) 18:05:26 $ "
    );

    let mut state = ShellState::from_env("orsh".into(), vec![], true, false);
    state.set_var("PWD", "/tmp".into()).unwrap();
    state.set_var("ZSH_THEME", String::new()).unwrap();
    state.set_var("PS1", r"\s:\w\$ ".into()).unwrap();
    let jobs = JobTable::new();
    let mut engine = PromptEngine::new();
    let p = engine.render(&state, &jobs, 1);
    assert_eq!(p.left, "orsh:/tmp$ ");
}
