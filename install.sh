#!/bin/sh
# Builds dtpilot and installs it with its darktable panel for the current user:   ./install.sh
# Removes them again (your looks, runs and learned style stay):                   ./install.sh --uninstall
#
#   --photos DIR    learn your editing style from the photos you edited in DIR (read only)
#   --program FILE  install this dtpilot, and the dtpilot-window beside it, instead of building them
#
# `dtpilot install` does the installing and names every file it changes: the two programs in ~/.cargo/bin,
# ~/.local/share/dtpilot/, ~/.config/darktable/lua/dtpilot.lua and one line in ~/.config/darktable/luarc
# (a copy of a changed file stays beside it).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
data="$HOME/.local/share/dtpilot"
installed="$HOME/.cargo/bin/dtpilot"

say() { printf '%s\n' "$*"; }
fail() { printf 'dtpilot was not installed: %s\n' "$*" >&2; exit 1; }

photos="" given="" uninstall=""
while [ $# -gt 0 ]; do
  case "$1" in
    --uninstall) uninstall=1 ;;
    --photos) [ $# -ge 2 ] || fail "--photos needs a folder"; photos=$2; shift ;;
    --program) [ $# -ge 2 ] || fail "--program needs a file"; given=$2; shift ;;
    *) fail "unknown option $1 (see the top of install.sh)" ;;
  esac
  shift
done

if [ -z "${DTPILOT_SKIP_RUNNING_CHECK:-}" ] && pgrep -u "$(id -u)" -x darktable >/dev/null 2>&1; then
  fail "darktable is open; close it and run this again"
fi

if [ -n "$uninstall" ]; then
  [ -x "$installed" ] || { say "dtpilot is not installed."; exit 0; }
  exec "$installed" install --uninstall --confirm
fi

[ -z "$photos" ] || [ -d "$photos" ] || fail "no folder $photos"
if [ -z "$given" ]; then
  command -v cargo >/dev/null || fail "Rust is missing (Arch: sudo pacman -S rust; others: https://rustup.rs)"
  say "Building dtpilot, which takes a few minutes..."
  built="${CARGO_TARGET_DIR:-$here/target}"
  (cd "$here" && cargo build --quiet --locked --release -p pe-cli --features ai \
    && cargo build --quiet --locked --release -p pe-app) || fail "the build failed (see above)"
  given="$built/release/dtpilot"
fi
[ -f "$given" ] || fail "no file $given"
"$given" install --confirm || fail "see above"

if [ -n "$photos" ]; then
  say "Learning your style from $photos (read only)..."
  "$installed" taste "$photos" --out "$data/taste-run" >/dev/null || fail "could not learn from $photos"
  [ ! -e "$data/taste.json" ] || cp -p "$data/taste.json" "$data/taste.json.backup-$(date +%Y%m%d-%H%M%S)"
  cp "$data/taste-run/taste.json" "$data/taste.json"
fi
[ -f "$data/taste.json" ] || say "It makes a standard edit until it knows your style: ./install.sh --photos FOLDER"
