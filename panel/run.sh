#!/bin/sh
PANEL_DIRECTORY=$(cd "$(dirname "$0")" && pwd)
ASTAL_PREFIX="${ASTAL_PREFIX:-$HOME/.local}"
export LD_LIBRARY_PATH="$ASTAL_PREFIX/lib64:$ASTAL_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export GI_TYPELIB_PATH="$ASTAL_PREFIX/lib64/girepository-1.0:$ASTAL_PREFIX/lib/girepository-1.0${GI_TYPELIB_PATH:+:$GI_TYPELIB_PATH}"
LAYER_SHELL_LIBRARY=$(ls /usr/lib64/libgtk4-layer-shell.so* 2>/dev/null | head -1)
export LD_PRELOAD="$LAYER_SHELL_LIBRARY${LD_PRELOAD:+:$LD_PRELOAD}"
export CHAMP_DE_MARS_WORKSPACES="${CHAMP_DE_MARS_WORKSPACES:-$PANEL_DIRECTORY/../target/release/champ-de-mars-workspaces}"
exec gjs -m "$PANEL_DIRECTORY/main.js"
