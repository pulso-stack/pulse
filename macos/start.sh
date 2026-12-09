#!/bin/bash
#
# start.sh - Starts the Pulso dashboard on macOS and looks after the phone
#            (same logic as start.ps1 on Windows).
#
# What it does:
#   1. Finds adb (Pulso data folder, PATH, Android SDK, Homebrew).
#   2. Starts server.pl in the background (and restarts it if it dies).
#   3. Every 5 seconds checks "adb devices". When the phone shows up:
#        - adb reverse tcp:PORT tcp:PORT    -> the phone's "localhost" now reaches the Mac
#          (undo: adb reverse --remove tcp:PORT; it also goes away when the cable is unplugged)
#        - adb shell svc power stayon usb   -> the screen stays on while on USB
#          (undo: adb shell svc power stayon false)
#        - opens the page in the phone browser, once per connection.
#   When stopped (Ctrl+C or stop.sh), it undoes the reverse and the stay-on setting.
#
# Usage:
#   ./start.sh
#   ./start.sh --port 9090 --serial YOUR_SERIAL --browser com.android.chrome
# Log file: pulso.log, in this folder.
#
# Compatible with the bash 3.2 that ships with macOS.

set -u

PORT=8080
SERIAL=""
BROWSER="com.android.chrome"   # empty = let Android choose (it may show a chooser on the phone screen)

while [ $# -gt 0 ]; do
    case "$1" in
        --port|--serial|--browser)
            if [ $# -lt 2 ]; then echo "Missing value for $1"; exit 1; fi ;;
    esac
    case "$1" in
        --port)    PORT="${2:-}"; shift 2 ;;
        --serial)  SERIAL="${2:-}"; shift 2 ;;
        --browser) BROWSER="${2:-}"; shift 2 ;;
        *) echo "Unknown option: $1"; echo "Usage: $0 [--port N] [--serial S] [--browser PACKAGE]"; exit 1 ;;
    esac
done
case "$PORT" in ''|*[!0-9]*) echo "Invalid port: $PORT"; exit 1 ;; esac
if [ "$PORT" -lt 1024 ] || [ "$PORT" -gt 65535 ]; then echo "Invalid port: $PORT (use 1024 to 65535)"; exit 1; fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# Inside Pulso.app nothing is written into the app itself: the log and the PID go to
# ~/Library/Application Support/Pulso (where the app also keeps the adb it downloaded).
case "$SCRIPT_DIR" in
    *.app/Contents/*) DATA_DIR="$HOME/Library/Application Support/Pulso" ;;
    *)                DATA_DIR="$SCRIPT_DIR" ;;
esac
mkdir -p "$DATA_DIR"
LOG_FILE="$DATA_DIR/pulso.log"
PID_FILE="$DATA_DIR/pulso.pid"
URL="http://localhost:$PORT"

# ---------------------------------------------------------------------------
# Simple log. The file starts over once it passes 1 MB.
# ---------------------------------------------------------------------------
if [ -f "$LOG_FILE" ] && [ "$(wc -c < "$LOG_FILE")" -gt 1048576 ]; then rm -f "$LOG_FILE"; fi
log() {
    local line
    line="$(date '+%Y-%m-%d %H:%M:%S')  $*"
    echo "$line"
    echo "$line" >> "$LOG_FILE"
}

# ---------------------------------------------------------------------------
# Only one copy at a time (the PID is kept in pulso.pid).
# ---------------------------------------------------------------------------
if [ -f "$PID_FILE" ]; then
    old_pid="$(cat "$PID_FILE" 2>/dev/null)"
    if [ -n "$old_pid" ] && kill -0 "$old_pid" 2>/dev/null && ps -p "$old_pid" -o command= | grep -q 'start\.sh'; then
        log "Pulso is already running (PID $old_pid). Nothing to do."
        exit 0
    fi
fi
echo $$ > "$PID_FILE"

# ---------------------------------------------------------------------------
# Find adb
# ---------------------------------------------------------------------------
ADB=""
for candidate in "$HOME/Library/Application Support/Pulso/platform-tools/adb" \
                 "$(command -v adb 2>/dev/null)" \
                 "$HOME/Library/Android/sdk/platform-tools/adb" \
                 "/opt/homebrew/bin/adb" \
                 "/usr/local/bin/adb"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then ADB="$candidate"; break; fi
done
if [ -z "$ADB" ]; then
    log "ERROR: adb not found (looked in the Pulso data folder, PATH, ~/Library/Android/sdk and Homebrew)."
    rm -f "$PID_FILE"
    exit 1
fi
log "adb: $ADB"
"$ADB" start-server >/dev/null 2>&1

# Runs adb with a timeout (macOS has no "timeout" command).
# ADB_TIMEOUT = tenths of a second (150 = 15 s). Result in $RC (exit code) and $OUTPUT (text).
ADB_TIMEOUT=150
run_adb() {
    local tmp p i=0
    tmp="$(mktemp -t Pulso)"
    "$ADB" "$@" > "$tmp" 2>&1 &
    p=$!
    while kill -0 "$p" 2>/dev/null; do
        if [ "$i" -ge "$ADB_TIMEOUT" ]; then kill "$p" 2>/dev/null; break; fi
        sleep 0.1
        i=$((i + 1))
    done
    wait "$p" 2>/dev/null
    RC=$?
    if [ "$i" -ge "$ADB_TIMEOUT" ]; then RC=124; fi
    OUTPUT="$(cat "$tmp")"
    rm -f "$tmp"
}

# ---------------------------------------------------------------------------
# Server
# ---------------------------------------------------------------------------
SERVER_PID=""
SERVER_STARTED=0
QUICK_FAILURES=0    # how many times in a row the server died right after starting
WAIT_UNTIL=0        # pause before retrying when it keeps dying

server_responding() {
    # Checks that whatever answers on the port really is Pulso (the JSON has a "ready" field).
    curl -s -m 3 "$URL/api/stats" 2>/dev/null | grep -q '"ready"'
}

start_server_if_needed() {
    local now
    now="$(date +%s)"
    if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then return; fi
    if [ "$now" -lt "$WAIT_UNTIL" ]; then return; fi
    if server_responding; then return; fi   # a Pulso server is already running on this port
    if [ -n "$SERVER_PID" ]; then
        wait "$SERVER_PID" 2>/dev/null
        if [ $((now - SERVER_STARTED)) -lt 15 ]; then QUICK_FAILURES=$((QUICK_FAILURES + 1)); else QUICK_FAILURES=0; fi
        if [ "$QUICK_FAILURES" -ge 3 ]; then
            log "Server died $QUICK_FAILURES times in a row. Port $PORT may be in use by another program. Retrying in 60 s."
            WAIT_UNTIL=$((now + 60))
            QUICK_FAILURES=0
            SERVER_PID=""
            return
        fi
        log "Server stopped. Restarting..."
    fi
    /usr/bin/perl "$SCRIPT_DIR/server.pl" --port "$PORT" >> "$LOG_FILE" 2>&1 &
    SERVER_PID=$!
    SERVER_STARTED="$now"
    log "Server started (PID $SERVER_PID) at $URL"
}

# ---------------------------------------------------------------------------
# Cleanup when stopped (Ctrl+C, stop.sh or logout)
# ---------------------------------------------------------------------------
CONNECTED=""
cleanup() {
    trap - INT TERM HUP EXIT
    ADB_TIMEOUT=50   # 5 s per command: launchd force-kills ~20 s after asking us to stop
    if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
        log "Stopping the server..."
        kill "$SERVER_PID" 2>/dev/null
    fi
    if [ -n "$CONNECTED" ]; then
        run_adb -s "$CONNECTED" reverse --remove "tcp:$PORT"
        run_adb -s "$CONNECTED" shell svc power stayon false
        log "Phone $CONNECTED restored (reverse removed, screen sleeps normally again)."
    fi
    rm -f "$PID_FILE"
    log "Pulso stopped."
    exit 0
}
trap cleanup INT TERM HUP EXIT

# ---------------------------------------------------------------------------
# Main loop
# ---------------------------------------------------------------------------
MISSES=0                # consecutive polls without the phone (disconnected only after 3)
LAST_NOTICE=""          # avoids repeating the same log line every 5 s
LAST_REVERSE_NOTICE=""
while true; do
    start_server_if_needed

    run_adb devices
    if [ "$RC" -ne 0 ]; then sleep 5 & wait $!; continue; fi   # transient adb failure: try again

    # Serials that are ready ("device") and the ones still waiting (unauthorized/offline).
    READY="$(printf '%s\n' "$OUTPUT" | awk '$2 == "device" && $1 ~ /^[A-Za-z0-9._:-]+$/ { print $1 }')"
    WAITING="$(printf '%s\n' "$OUTPUT" | awk '($2 == "unauthorized" || $2 == "offline") { printf "%s (%s) ", $1, $2 }')"

    TARGET=""
    if [ -n "$SERIAL" ]; then
        if printf '%s\n' "$READY" | grep -qx -- "$SERIAL"; then TARGET="$SERIAL"; fi
    else
        TARGET="$(printf '%s\n' "$READY" | head -n 1)"
    fi

    if [ -z "$TARGET" ]; then
        MISSES=$((MISSES + 1))
        if [ -n "$CONNECTED" ] && [ "$MISSES" -ge 3 ]; then log "Phone $CONNECTED disconnected."; CONNECTED=""; fi
        if [ -n "$WAITING" ]; then notice="Phone waiting: $WAITING. See the README (unauthorized/offline)."
        else notice="No phone connected."; fi
        if [ "$notice" != "$LAST_NOTICE" ]; then log "$notice"; LAST_NOTICE="$notice"; fi
    else
        MISSES=0; LAST_NOTICE=""
        # The reverse disappears when the cable is unplugged or adb restarts: always check.
        run_adb -s "$TARGET" reverse --list
        if ! printf '%s\n' "$OUTPUT" | grep -q "tcp:$PORT tcp:$PORT"; then
            run_adb -s "$TARGET" reverse "tcp:$PORT" "tcp:$PORT"
            if [ "$RC" -eq 0 ]; then msg="adb reverse tcp:$PORT -> ok"; else msg="adb reverse tcp:$PORT -> failed: $OUTPUT"; fi
            if [ "$msg" != "$LAST_REVERSE_NOTICE" ]; then log "$msg"; LAST_REVERSE_NOTICE="$msg"; fi
        fi
        if [ "$CONNECTED" != "$TARGET" ]; then
            log "Phone $TARGET connected."
            run_adb -s "$TARGET" shell svc power stayon usb
            if [ "$RC" -eq 0 ]; then log "Keep screen on while on USB -> ok"; else log "Keep screen on while on USB -> failed: $OUTPUT"; fi
            if [ -n "$BROWSER" ]; then
                run_adb -s "$TARGET" shell am start -a android.intent.action.VIEW -d "$URL" -p "$BROWSER"
            else
                run_adb -s "$TARGET" shell am start -a android.intent.action.VIEW -d "$URL"
            fi
            if [ "$RC" -eq 0 ] && ! printf '%s' "$OUTPUT" | grep -q 'Error'; then log "Page opened on the phone ($URL)."
            else log "Could not open the page: $OUTPUT  (is the browser '$BROWSER' enabled? see the README)"; fi
            CONNECTED="$TARGET"
        fi
    fi
    sleep 5 & wait $!   # this way Ctrl+C is handled immediately
done
