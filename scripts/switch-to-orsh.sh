#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
INSTALL_PATH="/usr/local/bin/orsh"
FALLBACK_SHELL="/usr/bin/zsh"
TARGET_USER="${SUDO_USER:-$USER}"
TARGET_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6)"
BIN_PATH="$REPO_DIR/target/release/orsh"

usage() {
  cat <<'EOF'
Usage: scripts/switch-to-orsh.sh [OPTIONS]

Options:
  --status         Show current login shell, /etc/shells registration, and installed binary status
  --rollback       Safely restore default login shell to /usr/bin/zsh
  --bin PATH       Install from a specific release binary path
  --no-chsh        Install binary and ~/.orshrc without running chsh
  -h, --help       Show this help message
EOF
}

show_status() {
  local current_sh
  current_sh="$(getent passwd "$TARGET_USER" | cut -d: -f7)"
  echo "User:          $TARGET_USER ($TARGET_HOME)"
  echo "Login shell:   $current_sh"
  if grep -Fxq "$INSTALL_PATH" /etc/shells 2>/dev/null; then
    echo "/etc/shells:   registered ($INSTALL_PATH)"
  else
    echo "/etc/shells:   NOT registered"
  fi
  if [ -x "$INSTALL_PATH" ]; then
    echo "Installed bin: $("$INSTALL_PATH" --version)"
  else
    echo "Installed bin: not installed"
  fi
  if [ -f "$TARGET_HOME/.orshrc" ]; then
    echo "Config file:   $TARGET_HOME/.orshrc (present)"
  else
    echo "Config file:   $TARGET_HOME/.orshrc (absent; falls back to ~/.zshrc / ~/.bashrc)"
  fi
}

do_rollback() {
  if [ ! -x "$FALLBACK_SHELL" ]; then
    echo "ERROR: fallback shell $FALLBACK_SHELL not found" >&2
    exit 1
  fi
  sudo chsh -s "$FALLBACK_SHELL" "$TARGET_USER"
  echo "Rolled back login shell for $TARGET_USER to $FALLBACK_SHELL."
  echo "Existing ~/.zshrc and ~/.zsh_history were never modified."
  show_status
}

ensure_orshrc() {
  local rc="$TARGET_HOME/.orshrc"
  if [ -f "$rc" ]; then
    local backup="${rc}.bak.$(date +%Y%m%d%H%M%S)"
    cp -a "$rc" "$backup"
    echo "Backed up existing $rc -> $backup"
    return 0
  fi
  cat <<'EOF' > "$rc"
# ~/.orshrc — configuration for orsh (Enhanced Bash + Built-in fzf/Keybindings + Zsh Theme Layer)
#
# Built-in interactive features (zero plugins required):
#   Ctrl+R        Fuzzy history search (fzf)
#   Ctrl+T        Fuzzy multi-file insert (fzf)
#   Alt+C         Fuzzy directory jump (fzf)
#   **<Tab>       Context fzf trigger (files, cd, kill, ssh, export)
#   Right/Ctrl+E  Accept inline ghost autosuggestion
#   Alt+F         Accept next word of autosuggestion
#   Tab/Shift+Tab Context completion & interactive colored grid menu
#
# Compatibility: sources ~/.zshrc (or ~/.bashrc) via zero-fork compat bridge,
# leaving your original ~/.zshrc and ~/.zsh_history completely untouched.

if [ -r "$HOME/.zshrc" ]; then
  source "$HOME/.zshrc"
elif [ -r "$HOME/.bashrc" ]; then
  source "$HOME/.bashrc"
fi
EOF
  echo "Created $rc (preserving existing ~/.zshrc and ~/.zsh_history untouched)."
}

MODE="install"
NO_CHSH=0

while [ $# -gt 0 ]; do
  case "$1" in
    --status) MODE="status"; shift ;;
    --rollback) MODE="rollback"; shift ;;
    --no-chsh) NO_CHSH=1; shift ;;
    --bin)
      BIN_PATH="${2:?--bin requires a path}"
      shift 2
      ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "Unknown option: $1" >&2
      usage
      exit 2
      ;;
  esac
done

case "$MODE" in
  status)
    show_status
    exit 0
    ;;
  rollback)
    do_rollback
    exit 0
    ;;
esac

if [ ! -x "$BIN_PATH" ]; then
  echo "Building release binary..."
  (cd "$REPO_DIR" && cargo build --release)
fi

if [ ! -x "$BIN_PATH" ]; then
  echo "ERROR: binary not found or not executable: $BIN_PATH" >&2
  exit 1
fi

# Smoke-check binary before replacing /usr/local/bin/orsh
"$BIN_PATH" --version
SMOKE="$("$BIN_PATH" --norc -c 'echo ORSH_SMOKE_OK')"
if [ "$SMOKE" != "ORSH_SMOKE_OK" ]; then
  echo "ERROR: release binary failed smoke check" >&2
  exit 1
fi

# Atomic install to /usr/local/bin/orsh
STAGE_BIN="${INSTALL_PATH}.new.$$"
sudo install -m 0755 "$BIN_PATH" "$STAGE_BIN"
sudo mv -f "$STAGE_BIN" "$INSTALL_PATH"
echo "Atomically installed $INSTALL_PATH ($("$INSTALL_PATH" --version))"

# Idempotently register in /etc/shells
if ! grep -Fxq "$INSTALL_PATH" /etc/shells; then
  echo "$INSTALL_PATH" | sudo tee -a /etc/shells >/dev/null
  echo "Registered $INSTALL_PATH in /etc/shells"
else
  echo "$INSTALL_PATH already registered in /etc/shells"
fi

ensure_orshrc

if [ "$NO_CHSH" -eq 0 ]; then
  sudo chsh -s "$INSTALL_PATH" "$TARGET_USER"
  echo "Switched default login shell for $TARGET_USER to $INSTALL_PATH."
  echo "Rollback anytime with: $SCRIPT_DIR/switch-to-orsh.sh --rollback"
fi

show_status
