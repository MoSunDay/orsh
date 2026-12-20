#!/usr/bin/env bash
set -euo pipefail

MAX_NEW_LINES=400
MAX_ITER_LINES=800
FAIL=0

check_file() {
  local path="$1"
  local lines
  lines=$(wc -l < "$path")
  if [ "$lines" -gt "$MAX_NEW_LINES" ]; then
    echo "FAIL: $path has $lines lines (limit $MAX_NEW_LINES)"
    FAIL=1
  fi
}

while IFS= read -r -d '' f; do
  check_file "$f"
done < <(find src tests scripts -type f \( -name '*.rs' -o -name '*.py' -o -name '*.sh' \) -print0 2>/dev/null)

# Enforce 0 `class` declarations in Python scripts (pure-functional global rule)
while IFS= read -r -d '' pyf; do
  if grep -nE '^[[:space:]]*class[[:space:]]+[A-Za-z_]' "$pyf"; then
    echo "FAIL: Python file $pyf contains class declaration (forbidden by pure-functional rule)"
    FAIL=1
  fi
done < <(find scripts -type f -name '*.py' -print0 2>/dev/null)

if [ "$FAIL" -ne 0 ]; then
  echo "line/style gate FAILED (new <= $MAX_NEW_LINES, iter <= $MAX_ITER_LINES, python 0 class)"
  exit 1
fi
echo "line limits & pure-functional gate OK (all files <= $MAX_NEW_LINES lines, 0 Python classes)"
