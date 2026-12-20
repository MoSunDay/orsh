//! Built-in zero-fork Oh-My-Zsh themes (`ys`, `robbyrussell`, `agnoster`, `af-magic`,
//! `bira`, `eastwood`, `clean`) plus dynamic `.zsh-theme` fallback loader.

use std::fs;
use std::path::Path;

use crate::prompt::escape::{render_zsh_prompt, PromptContext};
use crate::prompt::git::{VcsInfo, VcsKind};

/// Rendered `(PROMPT, RPROMPT)` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPrompt {
    pub left: String,
    pub right: String,
}

/// Renders the requested theme name, falling back to dynamic `.zsh-theme` lookup then `ys`.
pub fn render_theme(name: &str, ctx: &PromptContext, zsh_dir: Option<&Path>) -> RenderedPrompt {
    let key = name.trim();
    match key {
        "" | "ys" => RenderedPrompt {
            left: render_ys(ctx),
            right: String::new(),
        },
        "robbyrussell" => RenderedPrompt {
            left: render_robbyrussell(ctx),
            right: String::new(),
        },
        "agnoster" => RenderedPrompt {
            left: render_agnoster(ctx),
            right: String::new(),
        },
        "af-magic" => render_af_magic(ctx),
        "bira" => RenderedPrompt {
            left: render_bira(ctx),
            right: String::new(),
        },
        "eastwood" => RenderedPrompt {
            left: render_eastwood(ctx),
            right: String::new(),
        },
        "clean" => RenderedPrompt {
            left: render_clean(ctx),
            right: String::new(),
        },
        other => {
            if let Some(loaded) = try_load_zsh_theme(other, ctx, zsh_dir) {
                return loaded;
            }
            RenderedPrompt {
                left: render_ys(ctx),
                right: String::new(),
            }
        }
    }
}

/// Pixel-exact native renderer for Oh-My-Zsh `ys` theme:
/// `# user @ host in ~/path on git:branch o/x [HH:MM:SS] C:code\n$ `
pub fn render_ys(ctx: &PromptContext) -> String {
    let mut out = String::with_capacity(192);
    out.push('\n');
    // `%{$terminfo[bold]$fg[blue]%}#%{$reset_color%} `
    out.push_str("\x1b[1m\x1b[34m#\x1b[00m ");
    // `%(#,%{$bg[yellow]%}%{$fg[black]%}%n%{$reset_color%},%{$fg[cyan]%}%n) `
    if ctx.is_root {
        out.push_str("\x1b[43m\x1b[30m");
        out.push_str(&ctx.user);
        out.push_str("\x1b[00m ");
    } else {
        out.push_str("\x1b[36m");
        out.push_str(&ctx.user);
        out.push(' ');
    }
    // `%{$reset_color%}@ %{$fg[green]%}%m %{$reset_color%}in %{$terminfo[bold]$fg[yellow]%}%~%{$reset_color%}`
    out.push_str("\x1b[00m@ \x1b[32m");
    out.push_str(ctx.short_host());
    out.push_str(" \x1b[00min \x1b[1m\x1b[33m");
    out.push_str(&ctx.tilde_cwd());
    out.push_str("\x1b[00m");

    // VCS info (`hg` / `git` / `svn`)
    if let Some(vcs) = &ctx.vcs {
        let label = match vcs.kind {
            VcsKind::Git => "git",
            VcsKind::Hg => "hg",
            VcsKind::Svn => "svn",
        };
        out.push_str(" \x1b[00mon\x1b[34m ");
        out.push_str(label);
        out.push_str(":\x1b[36m");
        out.push_str(&vcs.branch);
        if let Some(act) = &vcs.action {
            out.push('|');
            out.push_str(act);
        }
        if !vcs.hide_dirty {
            if vcs.dirty {
                out.push_str(" \x1b[31mx");
            } else {
                out.push_str(" \x1b[32mo");
            }
        }
        out.push_str("\x1b[00m");
    }

    // Virtualenv (` ${fg[green]}${VIRTUAL_ENV:t} ${reset_color}%`)
    if let Some(venv) = &ctx.virtualenv {
        if !venv.is_empty() {
            let base = Path::new(venv)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(venv);
            out.push_str(" \x1b[32m");
            out.push_str(base);
            out.push_str(" \x1b[00m%");
        }
    }

    // ` [%*] %(?,,C:%{$fg[red]%}%?%{$reset_color%})\n%{$terminfo[bold]$fg[red]%}$ %{$reset_color%}`
    let t = ctx.local_time();
    out.push_str(&format!(" [{:02}:{:02}:{:02}] ", t.hour, t.min, t.sec));
    if ctx.last_status != 0 {
        out.push_str(&format!("C:\x1b[31m{}\x1b[00m", ctx.last_status));
    }
    out.push_str("\n\x1b[1m\x1b[31m$ \x1b[00m");
    out
}

/// Oh-My-Zsh `robbyrussell` theme: `➜  dir git:(branch) ✗ `
pub fn render_robbyrussell(ctx: &PromptContext) -> String {
    let arrow_col = if ctx.last_status == 0 {
        "\x1b[1;32m"
    } else {
        "\x1b[1;31m"
    };
    let dir = PromptContext::tail_components(&ctx.tilde_cwd(), 1);
    let mut out = format!("{arrow_col}➜\x1b[00m  \x1b[36m{dir}\x1b[00m");
    if let Some(vcs) = &ctx.vcs {
        out.push_str(&format!(
            " \x1b[1;34mgit:(\x1b[31m{}\x1b[34m)\x1b[00m",
            vcs.branch
        ));
        if vcs.dirty && !vcs.hide_dirty {
            out.push_str(" \x1b[33m✗\x1b[00m");
        }
    }
    out.push(' ');
    out
}

/// Oh-My-Zsh `agnoster` powerline-style theme.
pub fn render_agnoster(ctx: &PromptContext) -> String {
    let mut out = String::with_capacity(160);
    if ctx.last_status != 0 || ctx.is_root || ctx.job_count > 0 {
        out.push_str("\x1b[40m");
        if ctx.last_status != 0 {
            out.push_str("\x1b[31m ✘ ");
        }
        if ctx.is_root {
            out.push_str("\x1b[33m ⚡ ");
        }
        if ctx.job_count > 0 {
            out.push_str("\x1b[36m ⚙ ");
        }
        out.push_str("\x1b[00m");
    }
    out.push_str(&format!("\x1b[44;30m {} \x1b[00m", ctx.tilde_cwd()));
    if let Some(vcs) = &ctx.vcs {
        let bg = if vcs.dirty && !vcs.hide_dirty {
            "\x1b[43;30m"
        } else {
            "\x1b[42;30m"
        };
        out.push_str(&format!("{bg}  {} \x1b[00m", vcs.branch));
    }
    out.push(' ');
    out
}

/// Oh-My-Zsh `af-magic` theme (with right-hand `user@host` RPROMPT).
pub fn render_af_magic(ctx: &PromptContext) -> RenderedPrompt {
    let mut left = format!("\x1b[36m{}\x1b[00m", ctx.tilde_cwd());
    if let Some(vcs) = &ctx.vcs {
        let mark = if vcs.dirty && !vcs.hide_dirty {
            "*"
        } else {
            ""
        };
        left.push_str(&format!(" \x1b[33m({}{mark})\x1b[00m", vcs.branch));
    }
    left.push_str("\n\x1b[32m»\x1b[00m ");
    let right = format!("\x1b[38;5;242m{}@{}\x1b[00m", ctx.user, ctx.short_host());
    RenderedPrompt { left, right }
}

/// Oh-My-Zsh `bira` two-line theme.
pub fn render_bira(ctx: &PromptContext) -> String {
    let user_col = if ctx.is_root {
        "\x1b[1;31m"
    } else {
        "\x1b[1;32m"
    };
    let mut out = format!(
        "\n\x1b[36m╭─{user_col}{}@{}\x1b[00m \x1b[1;33m{}\x1b[00m",
        ctx.user,
        ctx.short_host(),
        ctx.tilde_cwd()
    );
    if let Some(vcs) = &ctx.vcs {
        let mark = if vcs.dirty && !vcs.hide_dirty {
            " ✗"
        } else {
            ""
        };
        out.push_str(&format!(" \x1b[35m({}{mark})\x1b[00m", vcs.branch));
    }
    let sym = if ctx.is_root { "#" } else { "$" };
    out.push_str(&format!("\n\x1b[36m╰─\x1b[1;31m{sym}\x1b[00m "));
    out
}

/// Oh-My-Zsh `eastwood` theme.
pub fn render_eastwood(ctx: &PromptContext) -> String {
    let mut out = String::new();
    if let Some(vcs) = &ctx.vcs {
        let dirty = if vcs.dirty && !vcs.hide_dirty {
            "*"
        } else {
            ""
        };
        out.push_str(&format!("\x1b[32m[{}{dirty}]\x1b[00m ", vcs.branch));
    }
    out.push_str(&format!(
        "\x1b[33m{}\x1b[00m\x1b[31m%\x1b[00m ",
        ctx.tilde_cwd()
    ));
    out
}

/// Oh-My-Zsh `clean` theme.
pub fn render_clean(ctx: &PromptContext) -> String {
    let mut out = format!(
        "\x1b[32m{}\x1b[00m \x1b[36m{}\x1b[00m",
        ctx.user,
        ctx.tilde_cwd()
    );
    if let Some(vcs) = &ctx.vcs {
        let dirty = if vcs.dirty && !vcs.hide_dirty {
            "*"
        } else {
            ""
        };
        out.push_str(&format!(" \x1b[33m({}{dirty})\x1b[00m", vcs.branch));
    }
    out.push_str(" > ");
    out
}

/// Dynamically parses an external `~/.oh-my-zsh/themes/<name>.zsh-theme` file,
/// extracting `PROMPT`/`PS1`, `RPROMPT`, and `ZSH_THEME_GIT_PROMPT_*` settings.
pub fn try_load_zsh_theme(
    name: &str,
    ctx: &PromptContext,
    zsh_dir: Option<&Path>,
) -> Option<RenderedPrompt> {
    let base = zsh_dir?;
    let candidates = [
        base.join("custom/themes").join(format!("{name}.zsh-theme")),
        base.join("themes").join(format!("{name}.zsh-theme")),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let content = fs::read_to_string(path).ok()?;

    let mut prompt_tpl = None::<String>;
    let mut rprompt_tpl = None::<String>;
    let mut git_prefix = "(".to_owned();
    let mut git_suffix = ")".to_owned();
    let mut git_dirty = "*".to_owned();
    let mut git_clean = String::new();

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(v) =
            extract_assignment(line, "PROMPT").or_else(|| extract_assignment(line, "PS1"))
        {
            prompt_tpl = Some(v);
        } else if let Some(v) =
            extract_assignment(line, "RPROMPT").or_else(|| extract_assignment(line, "RPS1"))
        {
            rprompt_tpl = Some(v);
        } else if let Some(v) = extract_assignment(line, "ZSH_THEME_GIT_PROMPT_PREFIX") {
            git_prefix = v;
        } else if let Some(v) = extract_assignment(line, "ZSH_THEME_GIT_PROMPT_SUFFIX") {
            git_suffix = v;
        } else if let Some(v) = extract_assignment(line, "ZSH_THEME_GIT_PROMPT_DIRTY") {
            git_dirty = v;
        } else if let Some(v) = extract_assignment(line, "ZSH_THEME_GIT_PROMPT_CLEAN") {
            git_clean = v;
        }
    }

    let tpl = prompt_tpl?;
    let git_str = format_dynamic_git(
        ctx.vcs.as_ref(),
        &git_prefix,
        &git_suffix,
        &git_dirty,
        &git_clean,
    );
    let left_raw = tpl
        .replace("$(git_prompt_info)", &git_str)
        .replace("${git_info}", &git_str);
    let right_raw = rprompt_tpl
        .unwrap_or_default()
        .replace("$(git_prompt_info)", &git_str);

    Some(RenderedPrompt {
        left: render_zsh_prompt(&left_raw, ctx),
        right: render_zsh_prompt(&right_raw, ctx),
    })
}

fn format_dynamic_git(
    vcs: Option<&VcsInfo>,
    prefix: &str,
    suffix: &str,
    dirty_s: &str,
    clean_s: &str,
) -> String {
    let Some(v) = vcs else {
        return String::new();
    };
    let status = if v.hide_dirty {
        ""
    } else if v.dirty {
        dirty_s
    } else {
        clean_s
    };
    format!("{prefix}{}{status}{suffix}", v.branch)
}

fn extract_assignment(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?.trim_start();
    let val = rest.strip_prefix('=')?.trim();
    if val.len() >= 2
        && ((val.starts_with('\'') && val.ends_with('\''))
            || (val.starts_with('"') && val.ends_with('"')))
    {
        return Some(val[1..val.len() - 1].to_owned());
    }
    Some(val.to_owned())
}
