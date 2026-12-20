//! Additional built-in zero-fork Oh-My-Zsh themes:
//! `avit`, `dst`, `rkj-repos`, `gentoo`, `simple`, `minimal`.

use crate::prompt::escape::PromptContext;
use crate::prompt::themes::RenderedPrompt;

/// Oh-My-Zsh `avit` theme: blue 3-component path + git branch + `▶` prompt with right error mark.
pub fn render_avit(ctx: &PromptContext) -> RenderedPrompt {
    let dir = PromptContext::tail_components(&ctx.tilde_cwd(), 3);
    let mut left = format!("\n\x1b[1;34m{dir}\x1b[00m");
    if let Some(vcs) = &ctx.vcs {
        let dirty = if vcs.dirty && !vcs.hide_dirty {
            " \x1b[33m✗\x1b[00m"
        } else {
            ""
        };
        left.push_str(&format!(" \x1b[32m{}\x1b[00m{dirty}", vcs.branch));
    }
    let arrow_col = if ctx.is_root { "\x1b[31m" } else { "\x1b[37m" };
    left.push_str(&format!("\n{arrow_col}▶\x1b[00m "));
    let right = if ctx.last_status != 0 {
        "\x1b[1;31m⍉\x1b[00m".to_owned()
    } else {
        String::new()
    };
    RenderedPrompt { left, right }
}

/// Oh-My-Zsh `dst` theme: `user@host: ~/path branch\n$ ` + right `[HH:MM:SS]` + `FAIL` banner.
pub fn render_dst(ctx: &PromptContext) -> RenderedPrompt {
    let mut left = String::with_capacity(140);
    if ctx.last_status != 0 {
        left.push_str("\x1b[31mFAIL\x1b[00m\n");
    }
    left.push_str(&format!(
        "\n\x1b[35m{}\x1b[00m@\x1b[33m{}\x1b[00m: \x1b[1;34m{}\x1b[00m",
        ctx.user,
        ctx.short_host(),
        ctx.tilde_cwd()
    ));
    if let Some(vcs) = &ctx.vcs {
        let dirty = if vcs.dirty && !vcs.hide_dirty {
            "\x1b[31m!"
        } else {
            ""
        };
        left.push_str(&format!(" \x1b[32m{}{dirty}\x1b[00m", vcs.branch));
    }
    let pchar = if ctx.is_root {
        "\x1b[31m#\x1b[00m"
    } else {
        "$"
    };
    left.push_str(&format!("\n{pchar} "));
    let t = ctx.local_time();
    let right = format!("\x1b[32m[{:02}:{:02}:{:02}]\x1b[00m", t.hour, t.min, t.sec);
    RenderedPrompt { left, right }
}

/// Oh-My-Zsh `rkj-repos` two-line developer theme with `[HH:MM:SS] user@host ~/path (git)`.
pub fn render_rkj_repos(ctx: &PromptContext) -> RenderedPrompt {
    let t = ctx.local_time();
    let user_col = if ctx.is_root {
        "\x1b[1;31m"
    } else {
        "\x1b[32m"
    };
    let mut left = format!(
        "\n\x1b[34m┌─[\x1b[33m{:02}:{:02}:{:02}\x1b[34m]─[{user_col}{}@{}\x1b[34m]─[\x1b[1;36m{}\x1b[34m]",
        t.hour,
        t.min,
        t.sec,
        ctx.user,
        ctx.short_host(),
        ctx.tilde_cwd()
    );
    if let Some(vcs) = &ctx.vcs {
        let mark = if vcs.dirty && !vcs.hide_dirty {
            " \x1b[33m✱"
        } else {
            ""
        };
        left.push_str(&format!(" \x1b[35mgit:{}{mark}\x1b[00m", vcs.branch));
    }
    let err = if ctx.last_status != 0 {
        format!(" \x1b[31m[{}]\x1b[00m", ctx.last_status)
    } else {
        String::new()
    };
    let sym = if ctx.is_root { "#" } else { "$" };
    left.push_str(&format!("{err}\n\x1b[34m└─{sym}\x1b[00m "));
    RenderedPrompt {
        left,
        right: String::new(),
    }
}

/// Oh-My-Zsh `gentoo` classic theme: `user@host ~/path (branch*) $ `.
pub fn render_gentoo(ctx: &PromptContext) -> RenderedPrompt {
    let mut left = if ctx.is_root {
        format!(
            "\x1b[1;31m{} \x1b[34m{}\x1b[00m",
            ctx.short_host(),
            PromptContext::tail_components(&ctx.tilde_cwd(), 1)
        )
    } else {
        format!(
            "\x1b[1;32m{}@{}\x1b[00m \x1b[1;34m{}\x1b[00m",
            ctx.user,
            ctx.short_host(),
            ctx.tilde_cwd()
        )
    };
    if let Some(vcs) = &ctx.vcs {
        let dirty = if vcs.dirty && !vcs.hide_dirty {
            "\x1b[31m*"
        } else {
            ""
        };
        left.push_str(&format!(
            " \x1b[35m(\x1b[32m{}{dirty}\x1b[35m)\x1b[00m",
            vcs.branch
        ));
    }
    let sym = if ctx.is_root { "#" } else { "$" };
    left.push_str(&format!(" \x1b[1;34m{sym}\x1b[00m "));
    RenderedPrompt {
        left,
        right: String::new(),
    }
}

/// Oh-My-Zsh `simple` theme: green `~/path (branch*) `.
pub fn render_simple(ctx: &PromptContext) -> RenderedPrompt {
    let col = if ctx.is_root { "\x1b[31m" } else { "\x1b[32m" };
    let mut left = format!("{col}{}\x1b[00m", ctx.tilde_cwd());
    if let Some(vcs) = &ctx.vcs {
        let mark = if vcs.dirty && !vcs.hide_dirty {
            " \x1b[33m✗"
        } else {
            ""
        };
        left.push_str(&format!(
            " \x1b[1;34m({}{mark}\x1b[1;34m)\x1b[00m",
            vcs.branch
        ));
    }
    left.push(' ');
    RenderedPrompt {
        left,
        right: String::new(),
    }
}

/// Oh-My-Zsh `minimal` theme: `dir (branch)» `.
pub fn render_minimal(ctx: &PromptContext) -> RenderedPrompt {
    let dir = PromptContext::tail_components(&ctx.tilde_cwd(), 2);
    let mut left = dir;
    if let Some(vcs) = &ctx.vcs {
        let mark = if vcs.dirty && !vcs.hide_dirty {
            "*"
        } else {
            ""
        };
        left.push_str(&format!(" ({}{mark})", vcs.branch));
    }
    left.push_str("» ");
    RenderedPrompt {
        left,
        right: String::new(),
    }
}
