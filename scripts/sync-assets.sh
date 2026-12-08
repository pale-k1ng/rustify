#!/usr/bin/env bash
# Sync the XPUI bundle into this working tree. Gitignored; never commit it.
set -euo pipefail
src="${SPOTIFY_XPUI_SRC:-C:/Users/Ario/AppData/Local/rea-agents/targets/spotify-xpui}"
dst="$(cd "$(dirname "$0")/.." && pwd)/assets"
[ -f "$src/index.html" ] || { echo "XPUI source not found at '$src' (set SPOTIFY_XPUI_SRC)" >&2; exit 1; }
mkdir -p "$dst"
cp -r "$src/." "$dst/"
echo "Copied XPUI bundle from '$src' to '$dst'."
