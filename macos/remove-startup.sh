#!/bin/bash
#
# remove-startup.sh - Undoes install-startup.sh.
# Unloads the LaunchAgent (this also stops the start.sh it started) and deletes the file.

set -u
LABEL="io.github.pulso"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"

launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
if [ -f "$PLIST" ]; then
    rm -f "$PLIST"
    echo "Startup removed: $PLIST"
else
    echo "Pulso startup was not installed."
fi
