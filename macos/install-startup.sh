#!/bin/bash
#
# install-startup.sh - Makes Pulso start by itself when you log in to the Mac.
#
# Creates a "LaunchAgent" (for your user only, no sudo) in ~/Library/LaunchAgents that runs
# start.sh at login. macOS may show the "Background Items Added" notification.
# To undo: remove-startup.sh
#
# Note: if the project lives in Documents, Desktop, Downloads or iCloud Drive, macOS may block
# the bash started at login (privacy protection). Errors go to
# ~/Library/Logs/pulso.launchd.log. Fix: move the folder somewhere else (e.g. ~/Pulso)
# or give /bin/bash "Full Disk Access" in System Settings > Privacy & Security.

set -eu
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
LABEL="io.github.pulso"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LAUNCHD_LOG="$HOME/Library/Logs/pulso.launchd.log"

# Escapes &, < and > so the path fits in the plist XML.
xml_escape() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

mkdir -p "$HOME/Library/LaunchAgents"
cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>/bin/bash</string>
        <string>$(xml_escape "$SCRIPT_DIR/start.sh")</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>StandardOutPath</key>
    <string>/dev/null</string>
    <key>StandardErrorPath</key>
    <string>$(xml_escape "$LAUNCHD_LOG")</string>
</dict>
</plist>
EOF
mkdir -p "$HOME/Library/Logs"
if ! plutil -lint "$PLIST"; then rm -f "$PLIST"; echo "ERROR: invalid plist, nothing was installed."; exit 1; fi

# Load it now as well (no need to log out and back in).
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
# Wait for the previous copy to finish its cleanup (up to 25 s) before loading again.
i=0
while launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1 && [ "$i" -lt 50 ]; do sleep 0.5; i=$((i + 1)); done
launchctl bootstrap "gui/$(id -u)" "$PLIST"
echo "Startup installed: $PLIST"
echo "Pulso has been started and will start by itself at every login."
