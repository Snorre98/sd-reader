#!/usr/bin/env bash
# install-test.sh — hermetic automated test suite for ./install.sh.
# Uses a temporary install directory and sentinel photo folder; never touches
# ~/.local/bin, ~/Pictures, or a service manager.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PASS=0
FAIL=0

pass() { printf '✓ %s\n' "$*"; PASS=$((PASS + 1)); }
fail() { printf '✗ %s\n' "$*" >&2; FAIL=$((FAIL + 1)); }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/sd-reader-install-test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# 1. Shell syntax checks.
for script in "$ROOT/install.sh" "$ROOT/tools/install-test.sh"; do
  if bash -n "$script"; then
    pass "bash -n $(basename "$script")"
  else
    fail "bash -n $(basename "$script")"
  fi
done

# 2. Help and argument validation.
if bash "$ROOT/install.sh" --help | grep -q -- "--bin-dir" \
  && bash "$ROOT/install.sh" --help | grep -q -- "--uninstall"; then
  pass "install.sh --help prints expected flags"
else
  fail "install.sh --help missing expected flags"
fi

if bash "$ROOT/install.sh" --definitely-not-an-option >/dev/null 2>&1; then
  fail "unknown option should fail"
else
  pass "unknown option is rejected"
fi

# 3. Fresh install into an isolated bin directory.
BIN_DIR="$TMP/bin"
PHOTOS="$TMP/Pictures"
mkdir -p "$PHOTOS"
printf 'do not touch\n' > "$PHOTOS/sentinel.jpg"
SENTINEL_BEFORE="$(cksum "$PHOTOS/sentinel.jpg")"

if bash "$ROOT/install.sh" --bin-dir "$BIN_DIR" >/dev/null; then
  pass "fresh install completes"
else
  fail "fresh install failed"
fi

if [ -x "$BIN_DIR/sd-reader" ]; then
  VERSION_OUTPUT="$("$BIN_DIR/sd-reader" --version 2>/dev/null || true)"
  if printf '%s' "$VERSION_OUTPUT" | grep -q '^sd-reader '; then
    pass "installed binary reports a version"
  else
    fail "installed binary --version output unexpected: $VERSION_OUTPUT"
  fi
else
  fail "installed binary missing or not executable"
fi

if [ "$(ls -A "$BIN_DIR")" = "sd-reader" ]; then
  pass "install leaves only sd-reader in the install directory"
else
  fail "unexpected files in install directory: $(ls -A "$BIN_DIR" | tr '\n' ' ')"
fi

# 4. Idempotent reinstall / upgrade.
if bash "$ROOT/install.sh" --bin-dir "$BIN_DIR" >/dev/null \
  && "$BIN_DIR/sd-reader" --version >/dev/null 2>&1 \
  && [ "$(ls -A "$BIN_DIR")" = "sd-reader" ]; then
  pass "re-running install upgrades cleanly"
else
  fail "reinstall failed or left temporary files"
fi

if [ "$(cksum "$PHOTOS/sentinel.jpg")" = "$SENTINEL_BEFORE" ]; then
  pass "install leaves user photos untouched"
else
  fail "install modified sentinel photo"
fi

# 5. Uninstall removes only the binary and is idempotent.
if bash "$ROOT/install.sh" --uninstall --bin-dir "$BIN_DIR" >/dev/null \
  && [ ! -e "$BIN_DIR/sd-reader" ]; then
  pass "--uninstall removes the installed binary"
else
  fail "--uninstall did not remove the binary"
fi

if [ "$(cksum "$PHOTOS/sentinel.jpg")" = "$SENTINEL_BEFORE" ]; then
  pass "--uninstall preserves user photos"
else
  fail "--uninstall modified sentinel photo"
fi

if bash "$ROOT/install.sh" --uninstall --bin-dir "$BIN_DIR" >/dev/null; then
  pass "--uninstall is idempotent"
else
  fail "second --uninstall failed"
fi

printf '\nSummary: %d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
