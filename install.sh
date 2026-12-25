#!/usr/bin/env bash
#
# Two-Car Garages — one-command installer.
# Linux / PengVIn / title build 1.0.2.1.
#
# What it does:
#   1. rebuilds story000.rpf with the two-car-garage data edits (a ~20 GB step),
#   2. swaps the rebuilt archive in via a symlink (original kept as story000.rpf.orig),
#   3. installs the signature-switch helper so the title accepts the rebuilt archive.
#
# Usage:  ./install.sh [path-to-game-folder]
#         (omit the path and it will prompt for it)
#
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VICERPF_VERSION="0.11.0"
VICERPF_URL="https://github.com/0x000NULL/vicerpf/releases/download/v${VICERPF_VERSION}/vicerpf-v${VICERPF_VERSION}-linux-x64.tar.gz"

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
[ -f "$EXE" ]       || die "$EXE not found — needed to read the archive keys."

# --- 2. vicerpf (auto-download the prebuilt release if missing) -------------
say "locating vicerpf"
VICERPF="$(command -v vicerpf 2>/dev/null || true)"
if [ -z "$VICERPF" ]; then
  TOOLS="$REPO/.tools"
  mkdir -p "$TOOLS"
  if [ ! -x "$TOOLS/vicerpf-bin" ]; then
    echo "vicerpf not found — downloading prebuilt v${VICERPF_VERSION} (one-time, ~10 MB)..."
    curl -fL --retry 2 "$VICERPF_URL" -o "$TOOLS/vicerpf.tar.gz" || die "download failed. Install vicerpf from https://github.com/0x000NULL/vicerpf/releases and re-run."
    mkdir -p "$TOOLS/vicerpf"
    tar xzf "$TOOLS/vicerpf.tar.gz" -C "$TOOLS/vicerpf"
    BIN="$(find "$TOOLS/vicerpf" -name vicerpf -type f -perm -u+x | head -1)"
    [ -n "$BIN" ] || BIN="$(find "$TOOLS/vicerpf" -name vicerpf -type f | head -1)"
    [ -n "$BIN" ] || die "could not find the vicerpf binary inside the download."
    chmod +x "$BIN"
    ln -sf "$BIN" "$TOOLS/vicerpf-bin"
  fi
  VICERPF="$TOOLS/vicerpf-bin"
fi
[ -x "$VICERPF" ] || die "vicerpf is not usable."
echo "using: $VICERPF"

# --- 3. free-space check (~20 GB for the rebuilt archive) -------------------
say "checking disk space"
FREE_KB="$(df -Pk "$STORY_DIR" | awk 'NR==2{print $4}')"
NEED_KB=$((20 * 1024 * 1024))
[ "$FREE_KB" -ge "$NEED_KB" ] || die "need ~20 GB free on $(df -Ph "$STORY_DIR" | awk 'NR==2{print $6}'); have $((FREE_KB/1024/1024)) GB."
echo "$((FREE_KB/1024/1024)) GB free — ok."

# --- 4. pick the clean source archive ---------------------------------------
cd "$STORY_DIR"
if [ -L story000.rpf ]; then
  # already installed: rebuild from the untouched backup
  [ -f story000.rpf.orig ] || die "story000.rpf is a symlink but story000.rpf.orig is missing — cannot find a clean source."
  SRC="story000.rpf.orig"
elif [ -f story000.rpf ]; then
  SRC="story000.rpf"
else
  die "no story000.rpf in $STORY_DIR."
fi
echo "source archive: $SRC"

# --- 5. repack (the ~20 GB step) --------------------------------------------
say "rebuilding story000.rpf with the two-car edits"
echo "this reads/writes ~20 GB and takes a few minutes — please wait..."
"$VICERPF" repack "$SRC" "$REPO/data" --exe "$EXE" -o story000-2car.rpf
[ -f story000-2car.rpf ] || die "repack did not produce story000-2car.rpf."
echo "rebuild complete."

# --- 6. swap the symlink in (keep the original) -----------------------------
say "installing the rebuilt archive"
if [ "$SRC" = "story000.rpf" ] && [ ! -f story000.rpf.orig ]; then
  mv story000.rpf story000.rpf.orig
fi
ln -sfn story000-2car.rpf story000.rpf
echo "story000.rpf -> story000-2car.rpf  (original kept as story000.rpf.orig)"

# --- 7. signature-switch helper ---------------------------------------------
say "installing the signature-switch helper"
MODS="$HOME/.local/share/PengVIn/mods/two-car-garages"
mkdir -p "$MODS"
cp "$REPO/dist/libgarage_probe.so" "$MODS/"
cp "$REPO/dist/mod.toml" "$MODS/"
echo "installed to $MODS"

# --- done ---------------------------------------------------------------------
say "done"
cat <<EOF
Two-Car Garages is installed. Launch the game through PengVIn and load your
save — your garages now hold two cars each.

To revert (archive and helper together):
    "$REPO/uninstall.sh" "$GAME"

Do not remove the helper mod alone while story000.rpf is still a symlink — the
title will trap at the menu (README: "If the game crashes at the menu").
EOF