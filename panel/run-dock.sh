#!/bin/sh
set -eu
umask 077
LOCAL_PREFIX="${ASTAL_PREFIX:-$HOME/.local}"
export PATH="$LOCAL_PREFIX/bin:$PATH"
export LD_LIBRARY_PATH="$LOCAL_PREFIX/lib64:$LOCAL_PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
PANEL_DIRECTORY=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
DOCK_CONFIGURATION="$XDG_RUNTIME_DIR/champ-de-mars-$WAYLAND_DISPLAY.dock.config"
gjs -m "$PANEL_DIRECTORY/dock-config.js" "$PANEL_DIRECTORY/dock.config" > "$DOCK_CONFIGURATION"
exec sfwbar -f "$DOCK_CONFIGURATION" -c "$PANEL_DIRECTORY/dock.css"
