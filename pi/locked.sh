#!/bin/sh
# Run a command while holding the shared Pi lock (other agents use viz too). Fails if someone else holds it.
#   pi/locked.sh ssh viz 'sudo systemctl restart np-slint'
LOCK=$HOME/Code/nowplaying-native-poc/.pi-lock
mkdir "$LOCK" 2>/dev/null || { echo "Pi is locked by: $(cat "$LOCK/owner" 2>/dev/null). Retry later." >&2; exit 75; }
echo app > "$LOCK/owner"
trap 'rm -rf "$LOCK"' EXIT INT TERM
"$@"
