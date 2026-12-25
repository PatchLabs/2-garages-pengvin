#!/usr/bin/env bash
#
# Two-Car Garages — one-command uninstaller.
# Linux / PengVIn / title build 1.0.2.1.
#
# Reverts everything install.sh did, in the safe order: the archive goes back
# first, the helper mod last — so the title is never left booting a rebuilt
# archive without its signature switch (which traps at the menu). Also repairs
# a stranded install: rebuilt archive still active while the helper is gone.
#
# Usage:  ./uninstall.sh [path-to-game-folder]
#         (omit the path and it will prompt for it)

set -euo pipefail

say()  { printf '\n\033[1m== %s ==\033[0m\n' "$*"; }
die()  { printf '\033[31mERROR: %s\033[0m\n' "$*" >&2; exit 1; }

# --- 1. game folder ----------------------------------------------------------
GAME="${1:-}"
if [ -z "$GAME" ]; then
  read -r -p "Path to your game folder (contains pack/ and game_scarlett_master.exe): " GAME
fi
[ -n "$GAME" ] || die "no game folder given."
GAME="$(cd "$GAME" 2>/dev/null && pwd)" || die "game folder not found: $GAME"

STORY_DIR="$GAME/pack/story000"
EXE="$GAME/game_scarlett_master.exe"
[ -d "$STORY_DIR" ] || die "$STORY_DIR not found — is this the right game folder (build 1.0.2.1)?"
[ -f "$EXE" ]       || die "$EXE not found — is this really the game folder?"

# --- 2. the game must not be running -----------------------------------------
# pgrep never matches itself; the PengVIn GUI launcher may stay open.
if pgrep -f 'game_scarlett_master' >/dev/null 2>&1 || pgrep -f 'pengvin run' >/dev/null 2>&1; then
  die "the game is running — close it first (reverting game files under a running title is unsafe)."
fi

# --- 3. revert the archive FIRST (the helper stays until the title is safe) --
say "reverting story000.rpf"
cd "$STORY_DIR"
if [ -L story000.rpf ]; then
  # rebuilt archive is active — this may be a stranded install
  [ -f story000.rpf.orig ] || die "story000.rpf is a symlink but story000.rpf.orig is missing — cannot restore a clean archive automatically. Put the original story000.rpf (build 1.0.2.1) back yourself, then re-run this script."
  rm story000.rpf                    # remove the symlink, not the target
  mv story000.rpf.orig story000.rpf  # original back in place
  echo "story000.rpf restored from story000.rpf.orig (regular file again)"
elif [ -f story000.rpf ]; then
  echo "story000.rpf is already a regular file (the original) — nothing to revert."
else
  echo "no story000.rpf in $STORY_DIR — nothing to revert."
fi

# --- 4. remove the helper mod LAST --------------------------------------------
say "removing the signature-switch helper"
MODS="$HOME/.local/share/PengVIn/mods/two-car-garages"
if [ -d "$MODS" ]; then
  rm -rf "$MODS"
  echo "removed $MODS"
else
  echo "helper not installed at $MODS — nothing to remove."
fi

# --- 5. offer to reclaim the rebuilt archive ----------------------------------
say "done — original archive back, helper removed."
if [ -f story000-2car.rpf ] && [ -t 0 ]; then
  read -r -p "Delete the rebuilt archive story000-2car.rpf (~20 GB)? [y/N] " ANS
  case "$ANS" in
    [yY]|[yY][eE][sS]) rm -f story000-2car.rpf && echo "deleted story000-2car.rpf" ;;
    *) echo "kept story000-2car.rpf — delete it any time to reclaim ~20 GB (install.sh repacks from scratch on the next install anyway)." ;;
  esac
fi