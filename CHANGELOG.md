# Changelog

## v0.2.0 (2026-12-20)

Wave 2 — 1:1 Bash 5.2 Alignment, Pure-Rust Zero-Fork Built-in `fzf`, Zsh Theme Expansion & Programmable Completion.

### Bash 5.2 Parity & Bug Sweep (12 -> 25 Official GNU Bash 5.2.21 EXACT PASS Suites)
- **FD, Redirection & `getopts` Overhaul**: Real `libc::getrlimit`/`setrlimit` `ulimit`, `{var}`/`{arr[idx]}` automatic FD allocation + `shopt -s varredir_close`, `read -ru3`/`-n` vs `-N`/`-t 0`, `saved_redir_fds` child cleanup & tail-call `exec_external_in_place`, recursive `getopts` `OPTIND` frames — eliminated all 3 GNU Bash timeouts (`getopts.tests` 58/58 EXACT PASS, `procsub.tests` 33/33 EXACT PASS, `redir.tests` & `vredir.tests` < 0.3 s).
- **Lexer, Parser & Expansion Fixes**: Split `comsub.rs` (embedded heredocs, `EOF)`/`))"` & multi-arm `case` state machine), O(N) `replace_glob` fast path, EOF-delimited heredocs, quote-aware `~`/`~N`/`~+N`/`~-N` tilde expansion, `${var@E/@P/@K/@k}`, `shopt -s patsub_replacement`, Bash 5.2 dynamic vars (`EPOCHSECONDS`, `EPOCHREALTIME`, `SRANDOM`, `BASH_VERSINFO`, `BASH_ARGV0`, `BASH_COMMAND`, `DIRSTACK`, `BASH_SOURCE`, `BASH_LINENO`).
- **Execution & Builtins**: `shopt -s lastpipe`, canonical AST pretty-printer for `declare -f`/`-F`/`type`/`export -f`, Shellshock-proof `BASH_FUNC_*%%` import (CVE-2014-6271/7169/6278 immune), `coproc [NAME] cmd`, `[k]+=v` array literals, `(( assoc[$key]++ ))`, `[[ -v arr[k] ]]` / `[[ -R ref ]]`, `printf '%(fmt)T'` & `printf -v arr[idx]`, `local -`, full 56-option Bash 5.2 `shopt` registry, `dirs`/`pushd`/`popd +N/-N/-n/-c/-l/-p/-v`, `mapfile -C/-c`, `wait -n`/`-p var`.
- **GNU Bash 5.2.21 Gate**: Expanded core byte-identical gate from 12 to **25/25 official suites (1,364/1,364 lines EXACT PASS)**.

### Pure-Rust Zero-Fork Built-in `fzf` Engine
- Added `src/fzf/fuzzy.rs` (fzf-v2 extended-search parser & scorer: multi-term AND, `'exact`, `^prefix`, `suffix$`, `^exact$`, `!` negation, smart-case, tightest-span refinement; scores 3,500+ history entries in **< 0.5 ms** in release).
- Added `src/fzf/native_ui.rs` (inline POSIX termios TUI with match highlighting, multi-select `Tab`, Emacs query editing, clean exit erase).
- Added `ORSH_FZF_MODE=native|external|auto` routing (default `auto`: pure-Rust zero-fork by default, automatically delegating to external `fzf` only when external-only flags like `--preview`/`--bind`/`--tmux` are configured).

### Zsh Theme Engine & Programmable Bash Completion
- Added multi-line `.zsh-theme` parser (`src/prompt/zsh_theme_loader.rs`) parsing 100+ real Oh-My-Zsh themes without subshell forks, plus 6 new built-in zero-fork themes (`avit`, `dst`, `rkj-repos`, `gentoo`, `simple`, `minimal` — 13 built-in total).
- Added Bash `PROMPT_COMMAND` (scalar & indexed array) + Zsh `precmd` hooks preserving `$?`, plus live `ZSH_THEME` / `PS1` hot switching (`unset ZSH_THEME`).
- Implemented real Bash 5.2 `complete`, `compgen`, `bind` (`-l`/`-p`/`-P`/`-q`/`-r`/`-x`), and `history` (`-c`/`-d`/`-a`/`-r`/`-w`/`-s`/`-p` + `$HISTCONTROL` `ignorespace`/`ignoredups`/`ignoreboth`/`erasedups`), wiring `-W`, `-F` (`COMP_WORDS`/`COMP_CWORD`/`COMP_LINE`/`COMP_POINT`/`COMPREPLY`), and `-D` directly into interactive Tab completion.
- Expanded real POSIX PTY E2E suite to **14/14 PASS** and total Rust test suite to **486/486 PASS**.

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
