# Changelog

## v0.1.0 (2026-12-20)

Initial production release of `orsh` — pure-Rust enhanced Bash with native Zsh interactive UX.

### Core Bash 5.2 Scripting Engine
- Zero-bloat POSIX/Linux system layer (`libc = "0.2"` only), strictly single-threaded and fork-safe.
- Full Bash 5.2 lexer, recursive-descent parser (including `for ((;;)) { ... }`, `select`, `case` `;&`/`;;&`, heredocs, process substitution), and 7-stage expansion engine.
- Dynamic scoping with `FastHashMap`, `IntFast(i64)` slot, sparse indexed & associative arrays, `nameref`, and bidirectional Zsh `typeset -U path` <-> `$PATH` synchronization.
- 64-bit Bash arithmetic evaluator + linear-time PikeVM POSIX ERE regex engine (`[[ =~ ]]` & `BASH_REMATCH`).
- 60+ POSIX/Bash/Zsh-compat builtins, permanent `exec` redirections, POSIX job control, and compiled zero-allocation hot-loop fast path (`fast_loop.rs`).
- Verified against 12 official GNU Bash 5.2.21 upstream `.tests` suites (797 lines 100% byte-identical) + 94 custom differential cases.

### Built-in Interactive UX & Zsh Theme Layer
- Zero-dependency raw Termios line editor with UTF-8/CJK/Emoji width handling, Emacs/Vi keymaps, syntax highlighting, bracketed paste, and flicker-free atomic rendering.
- Contiguous-arena `.zsh_history` store (full Zsh `0x83` metafy & multiline `\` support) with 1–3 us `zsh-autosuggestions` inline ghost suggestions.
- Built-in `fzf` integration (`Ctrl+R`, `Ctrl+T`, `Alt+C`, `**` triggers) enabled by default in interactive mode.
- Context-aware Tab completion with lazy `mtime`-invalidated `$PATH` cache, zero-fork `.git/refs` completion, tool/tmux providers, and interactive colored grid menu.
- Native Bash `$PS1` protocol renderer plus dedicated Zsh `%` escape theme engine (`ys`, `robbyrussell`, `agnoster`, `af-magic`, `bira`, `eastwood`, `clean`, dynamic `.zsh-theme`) backed by a zero-fork `.git/index` v2/v3/v4 + `libc::fstatat` inspector.
- Zero-fork `~/.orshrc` / `~/.zshrc` / `~/.bashrc` startup bridge with 150+ native OMZ `git`/directory aliases and full `xconsoler` (`Ctrl+G`) / `ag-tmux.sh` compatibility.

### Packaging & Deployment
- Added `scripts/switch-to-orsh.sh` (atomic `/usr/local/bin/orsh` install, `/etc/shells` registration, non-destructive `~/.orshrc`, `chsh`, `--status`, and `--rollback`).
- Added `scripts/bench_vs_zsh_bash.py`, `scripts/pty_e2e_verify.py`, and `scripts/run_gnu_bash_tests.py` (all strictly 0 `class` pure-functional Python).
