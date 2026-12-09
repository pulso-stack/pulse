#!/bin/bash
#
# stop.sh - Stops Pulso on macOS (the start.sh and server.pl from this folder).
#
# start.sh receives the signal and does its own cleanup: it stops the server and undoes what
# it did on the phone (adb reverse --remove and svc power stayon false). If any server.pl is
# left over, this script stops it.
# Use --keep-phone to leave the phone alone.
#
# Usage: ./stop.sh [--keep-phone]

set -u
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
case "$SCRIPT_DIR" in
    *.app/Contents/*) PID_FILE="$HOME/Library/Application Support/Pulso/pulso.pid" ;;
    *)                PID_FILE="$SCRIPT_DIR/pulso.pid" ;;
esac
KEEP_PHONE=0
[ "${1:-}" = "--keep-phone" ] && KEEP_PHONE=1

stopped=0
if [ -f "$PID_FILE" ]; then
    pid="$(cat "$PID_FILE" 2>/dev/null)"
    # Only stop it if that PID really is a start.sh.
    if [ -n "$pid" ] && ps -p "$pid" -o command= 2>/dev/null | grep -q 'start\.sh'; then
        if [ "$KEEP_PHONE" -eq 1 ]; then
            kill -KILL "$pid"       # no cleanup: the phone is left alone
            rm -f "$PID_FILE"
        else
            kill -TERM "$pid"       # start.sh does the cleanup
        fi
        echo "Stopped: start.sh (PID $pid)"
        stopped=1
        sleep 2
    fi
fi

# Leftover servers (started with the full path of this folder).
# (grep -F: the path is matched as plain text, even with parentheses or brackets in the folder name.)
# shellcheck disable=SC2009
for pid in $(ps -axo pid=,command= | grep -F "perl $SCRIPT_DIR/server.pl" | grep -v grep | awk '{ print $1 }'); do
    kill -TERM "$pid" 2>/dev/null && echo "Stopped: server.pl (PID $pid)" && stopped=1
done

[ "$stopped" -eq 0 ] && echo "Pulso was not running."
exit 0
