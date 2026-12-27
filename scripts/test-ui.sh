#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
# Use a disposable home and a private compositor. No running Refiled instance is contacted.
binary=$(cargo test --locked --no-run --message-format=json | python3 -c '
import json,sys
for item in map(json.loads,sys.stdin):
    if item.get("executable") and item["target"]["name"]=="refiled":
        print(item["executable"])
')
session=$(mktemp -d)
trap 'rm -rf -- "$session"' EXIT
unset DISPLAY WAYLAND_DISPLAY
export XDG_RUNTIME_DIR="$session" HOME="$session" XDG_CONFIG_HOME="$session/config" XDG_DATA_HOME="$session/data" XDG_CACHE_HOME="$session/cache"
export GTK_A11Y=none GSK_RENDERER=gl WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman
export REFILED_TEST_SESSION=isolated G_DEBUG=fatal-criticals
timeout 45 dbus-run-session -- cage -- "$binary" --ignored --exact ui::operations::integration::window_workflow --nocapture | tee "$session/result"
grep -q "test result: ok. 1 passed" "$session/result"
