#!/usr/bin/env bash
# =============================================================================
# install.sh — one-command setup, upgrade, and uninstall for sd-reader
#
# Takes a cloned checkout on Linux or macOS from source to an installed
# terminal application:
#
#   1. Checks the platform and Rust toolchain
#   2. Builds the release binary (`cargo build --release --locked`)
#   3. Atomically installs `~/.local/bin/sd-reader` (safe during upgrades)
#   4. Verifies the installed binary with `--version`
#
# Re-running ./install.sh safely upgrades the binary. sd-reader is a foreground
# TUI with no daemon, service, database, or config file, so none are installed.
# Uninstall removes only the installed binary and never touches your photos or
# the repository checkout.
# =============================================================================
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS="$(uname -s)"

BIN_DIR="${SD_READER_BIN_DIR:-$HOME/.local/bin}"
TARGET_DIR="${SD_READER_TARGET_DIR:-$ROOT/target}"
UNINSTALL=0

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

One-command setup, upgrade, and uninstall for sd-reader on Linux and macOS.

Options:
  --bin-dir <dir>   Binary install directory (default: $BIN_DIR)
  --uninstall       Remove the installed sd-reader binary (preserves photos)
  -h, --help        Show this help

Environment:
  SD_READER_BIN_DIR     Default binary install directory
  SD_READER_TARGET_DIR  Cargo target directory (default: <repo>/target)
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --bin-dir)
      [ "$#" -ge 2 ] && [ -n "$2" ] || { echo "✗ --bin-dir requires a path" >&2; exit 2; }
      BIN_DIR="$2"
      shift 2
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "✗ Unknown option: $1 (use --help)" >&2
      exit 2
      ;;
  esac
done

die() { printf '✗ %s\n' "$*" >&2; exit 1; }
info() { printf '  • %s\n' "$*"; }
ok() { printf '  ✓ %s\n' "$*"; }
warn() { printf '  ⚠ %s\n' "$*" >&2; }

if [ "$UNINSTALL" = "1" ]; then
  if [ -e "$BIN_DIR/sd-reader" ] || [ -L "$BIN_DIR/sd-reader" ]; then
    rm -f "$BIN_DIR/sd-reader"
    ok "Removed $BIN_DIR/sd-reader"
  else
    info "No installed binary at $BIN_DIR/sd-reader"
  fi
  info "Preserved your photos, configuration, and repository checkout."
  exit 0
fi

case "$OS" in
  Linux|Darwin) ;;
  *) die "Unsupported platform '$OS'; sd-reader supports Linux and macOS only" ;;
esac

# Find a rustup-installed toolchain even when the shell has not sourced it yet.
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
  PATH="$HOME/.cargo/bin:$PATH"
  export PATH
fi

command -v cargo >/dev/null 2>&1 || die "cargo is not on PATH — install Rust 1.95+ first (https://rustup.rs/)"
command -v rustc >/dev/null 2>&1 || die "rustc is not on PATH — install Rust 1.95+ first (https://rustup.rs/)"
ok "cargo: $(cargo --version)"
ok "rustc: $(rustc --version)"

mkdir -p "$BIN_DIR"
BIN_DIR="$(cd "$BIN_DIR" && pwd)"
case "$TARGET_DIR" in
  /*) ;;
  *) TARGET_DIR="$ROOT/$TARGET_DIR" ;;
esac

echo "==> Building sd-reader (release, locked)"
(
  cd "$ROOT"
  CARGO_TARGET_DIR="$TARGET_DIR" cargo build --release --locked --bin sd-reader
)

BUILT="$TARGET_DIR/release/sd-reader"
[ -x "$BUILT" ] || die "Build succeeded but $BUILT is missing"
"$BUILT" --version >/dev/null 2>&1 || die "Built binary failed its --version check"

TMP="$BIN_DIR/.sd-reader.tmp.$$"
trap 'rm -f "$TMP"' EXIT
cp "$BUILT" "$TMP"
chmod 755 "$TMP"
mv -f "$TMP" "$BIN_DIR/sd-reader"
trap - EXIT

ok "Installed $BIN_DIR/sd-reader ($("$BIN_DIR/sd-reader" --version))"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    warn "$BIN_DIR is not on your current PATH."
    info "Add to your shell rc (~/.bashrc or ~/.zshrc):  export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac

echo
echo "==> sd-reader setup complete"
info "Binary:  $BIN_DIR/sd-reader"
info "Run:     sd-reader [--source PATH] [--dest PATH] [--layout TEMPLATE]"
info "Upgrade: re-run ./install.sh"
info "Remove:  ./install.sh --uninstall (removes only the binary)"
info "No background service or configuration was installed; your Pictures folder is untouched."
