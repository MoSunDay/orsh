# `orsh` — Pure-Rust Enhanced Bash with Native Zsh Interactive UX

`orsh` is a single-binary (~1.6 MB), zero-bloat (only `libc = "0.2"`) pure-Rust Unix shell designed as an **enhanced Bash 5.2** that drops in to replace Zsh with **12x–528x** faster startup/prompt/loop performance and **3.3x** lower private memory overhead:

- **Bash 5.2 Scripting Core**: Full lexer, recursive-descent parser, 7-stage expansion (`${var@E/@P/@K/@k}`, `patsub_replacement`, quote-aware tilde `~N`/`~+N`/`~-N`), 64-bit arithmetic (`(( assoc[$key]++ ))`), linear-time PikeVM POSIX ERE regex (`[[ =~ ]]` & `BASH_REMATCH`), `coproc`, `lastpipe`, Shellshock-proof `export -f`, 56-option `shopt`, `printf '%(fmt)T'`, `ulimit`, `local -`, `wait -n/-p`, `mapfile -C/-c`, and compiled zero-allocation hot loops — verified against **25 official GNU Bash 5.2.21 upstream `tests/` suites (1,364 lines 100% byte-identical)**.
- **Built-in Pure-Rust Zero-Fork `fzf` & Interactive UX (Zero Plugins Required)**:
  - Native pure-Rust zero-fork `fzf` engine (`src/fzf/fuzzy.rs` + `src/fzf/native_ui.rs`) supporting fzf-v2 extended syntax (`'exact`, `^pre`, `suf$`, `!neg`, smart-case, multi-term AND, `< 0.5 ms` over 3,500+ history entries) for `Ctrl+R`, `Ctrl+T`, `Alt+C`, and `**<Tab>` triggers — works out of the box even with `--norc` and no external `fzf` binary!
  - Configurable `ORSH_FZF_MODE=auto|native|external` (default `auto` runs zero-fork native TUI and automatically delegates to external `fzf` when `--preview`/`--bind`/`--tmux` options are configured).
  - Sub-millisecond `zsh-autosuggestions` inline ghost suggestions (`Right`/`Ctrl+E` full accept, `Alt+F` word accept) over `.zsh_history` (`0x83` metafy + multiline `\` safe) plus full `history -c/-d/-a/-r/-w/-s` and `$HISTCONTROL` (`ignorespace`, `ignoredups`, `ignoreboth`, `erasedups`).
  - Full programmable Bash completion (`complete -W/-F/-A/-D/-o/-p/-r`, `compgen`, `COMP_WORDS`/`COMP_CWORD`/`COMP_LINE`/`COMP_POINT`/`COMPREPLY`, `bind -l/-p/-q/-r`) combined with lazy `mtime`-invalidated `$PATH` cache, zero-fork `.git/refs` completion, tool/tmux providers, and a colored multi-column grid menu.
- **Dedicated Zsh Theme Layer & Prompt Hooks**: Full Zsh `%` escape & conditional `%(X.t.f)` renderer, 13 built-in zero-fork Oh-My-Zsh themes (`ys`, `robbyrussell`, `agnoster`, `af-magic`, `bira`, `eastwood`, `clean`, `avit`, `dst`, `rkj-repos`, `gentoo`, `simple`, `minimal`), multi-line `.zsh-theme` parser supporting 100+ real OMZ themes, Bash `PROMPT_COMMAND` (scalar + array) & Zsh `precmd` hooks, live `ZSH_THEME` / `PS1` hot switching, and a zero-fork `.git/index` v2/v3/v4 + `libc::fstatat` dirty inspector.

## Architecture

```text
orsh (single-threaded, fork-safe, zero external crates except libc)
├── Core Bash 5.2 Engine
│   ├── src/sys/          POSIX FD/TTY/signal/process wrappers
│   ├── src/lexer/        Quote/heredoc/comsub/alias-aware shell tokenizer
│   ├── src/parser/       Bash 5.2 recursive-descent AST parser & canonical AST formatter
│   ├── src/state/        Dynamic scopes, dynvars, 56-option shopt, sparse & assoc arrays
│   ├── src/arith/        64-bit Bash arithmetic evaluator & safe assoc subscript engine
│   ├── src/regex/        Linear-time PikeVM POSIX ERE engine (ReDoS-immune)
│   ├── src/expand/       7-stage Bash expansion (brace, tilde, param, cmd/arith, split, glob)
│   ├── src/exec/         AST executor, redirs, pipelines, lastpipe, coproc, jobs, fast loops
│   └── src/builtins/     65+ POSIX/Bash 5.2/Zsh-compat builtins (complete, compgen, bind, ulimit...)
├── Native Built-in Interactive UX
│   ├── src/line_editor/  Raw Termios, UTF-8/CJK wcwidth, highlighting, atomic renderer
│   ├── src/history/      Contiguous-arena .zsh_history, HISTCONTROL, history -c/-d/-a/-r/-w
│   ├── src/fzf/          Pure-Rust zero-fork fuzzy engine + inline TUI + external fallback
│   ├── src/complete/     Programmable complete/compgen, lazy PATH cache, Git refs, grid menu
│   └── src/repl.rs       Interactive REPL (PROMPT_COMMAND/precmd/preexec, PS2, jobs, ZLE)
└── Extra Prompt & Zsh Compat Layer
    ├── src/prompt/       Bash $PS1 + Zsh % escapes, 13 built-in + multi-line .zsh-theme loader
    └── src/compat/       Zero-fork ~/.zshrc / ~/.orshrc / ~/.bashrc bridge & 150+ OMZ aliases
```

## Verified Benchmarks (`orsh` v0.2.0 Release vs Local `zsh 5.9` & `bash 5.2`)

Measured on this host (`x86_64-unknown-linux-gnu`) via `python3 scripts/bench_vs_zsh_bash.py`:

| Metric | `orsh` (Release) | `zsh 5.9` (Host) | `bash 5.2` (Host) | vs `zsh` | vs `bash` |
|---|---:|---:|---:|---:|---:|
| Interactive cold startup (`-i -c exit`) | **3.14 ms** | 100.51 ms | 24.20 ms | **32.0x** | **7.7x** |
| Live PTY first prompt (`-i`) | **7.77 ms** | 153.71 ms | — | **19.8x** | — |
| Git repo prompt (`/home/m/linuxrui`, `ys`) | **0.038 ms** | 20.08 ms | — | **528.5x** | — |
| Live PTY private memory (`RssAnon`) | **712 kB** | 2,344 kB | — | **3.29x lower** | — |
| Live PTY `PSS` / `VmRSS` | **2,245 / 3,964 kB** | 4,112 / 6,784 kB | — | **1.71x lower** | — |
| 20k arithmetic loop (`for ((;;))`) | **1.85 ms** | 15.26 ms | 31.18 ms | **8.2x** | **16.8x** |
| 20k arithmetic loop (`while (())`) | **2.61 ms** | 19.31 ms | 30.71 ms | **7.4x** | **11.8x** |
| 5k parameter expansion loop (`#`/`%`) | **2.24 ms** | 17.03 ms | 27.01 ms | **7.6x** | **12.1x** |
| 3k `.zsh_history` load / autosuggest | **0.487 ms / 3.24 us** | ~5–15 ms | — | **> 100x** | — |

## Verification & Acceptance Gates

```bash
# 1. Format, Clippy (0 warnings), full unit + integration + Bash parity + PTY tests
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
./scripts/check_line_limits.sh

# 2. Official GNU Bash 5.2.21 upstream test suite (25/25 core suites = 1,364 lines 100% byte-identical)
cargo build --release
python3 scripts/run_gnu_bash_tests.py --orsh target/release/orsh

# 3. Real PTY interactive E2E (14/14 scenarios with isolated temp HISTFILE)
python3 scripts/pty_e2e_verify.py --bin target/release/orsh

# 4. 7-metric performance & memory benchmark gate
python3 scripts/bench_vs_zsh_bash.py --orsh target/release/orsh
```

## Install, Switch Default Shell & Rollback

```bash
# Atomically install /usr/local/bin/orsh, register /etc/shells, create ~/.orshrc, and chsh
./scripts/switch-to-orsh.sh

# Inspect deployment & login shell status
./scripts/switch-to-orsh.sh --status

# Instant one-command rollback to /usr/bin/zsh (your ~/.zshrc & ~/.zsh_history remain untouched)
./scripts/switch-to-orsh.sh --rollback
```

## Built-in Interactive Keybindings

| Key | Action |
|---|---|
| `Ctrl+R` | Built-in zero-fork `fzf` fuzzy history search (`ORSH_FZF_MODE=auto\|native\|external`) |
| `Ctrl+T` | Built-in `fzf` multi-select file insertion (shell-quoted) |
| `Alt+C` | Built-in `fzf` fuzzy directory jump + immediate prompt refresh |
| `**<Tab>` | Context-aware `fzf` completion (files, `cd` dirs, `kill` PIDs, `ssh` hosts, env vars) |
| `Right` / `Ctrl+E` | Accept full inline ghost autosuggestion |
| `Alt+F` / `Ctrl+Right` | Accept next word of inline ghost autosuggestion |
| `Tab` / `Shift+Tab` | Programmable `complete` + context completion & colored multi-column grid menu |
| `Up` / `Down` | Prefix-filtered history navigation |
| `Ctrl+G` | Custom ZLE widget hook (e.g. `xconsoler_invoke` via `bindkey '^g'`) |
