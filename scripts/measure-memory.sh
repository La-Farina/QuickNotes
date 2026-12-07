#!/bin/sh
# Measure real process RSS in MB (decimal); exit nonzero above 50 MB.
# Usage: scripts/measure-memory.sh [path-to-quicknotes] [quicknotes args...]
set -eu
if [ ! -d /proc ]; then
    echo "Linux /proc is required" >&2
    exit 2
fi
binary=${1:-./target/release/quicknotes}
if [ "$#" -gt 0 ]; then shift; fi
if [ ! -x "$binary" ]; then
    echo "Build QuickNotes first: cargo build --release" >&2
    exit 2
fi
"$binary" "$@" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT INT TERM
sleep 3
if [ ! -r "/proc/$pid/status" ]; then
    echo "QuickNotes exited before measurement. Check GTK/Wayland/X11 errors or close other running QuickNotes instances." >&2
    exit 2
fi
rss_kib=$(awk '/^VmRSS:/ { print $2; exit }' "/proc/$pid/status")
if [ -z "$rss_kib" ]; then
    echo "Unable to read resident memory for PID $pid" >&2
    exit 2
fi
printf 'QuickNotes PID %s: RSS ' "$pid"
awk -v kib="$rss_kib" 'BEGIN { printf "%.2f MB (%.2f MiB)\n", kib*1024/1000000, kib/1024 }'
if [ -r "/proc/$pid/smaps_rollup" ]; then
    awk '/^Pss:/ {printf "Proportional set size (PSS): %.2f MB\n", $2*1024/1000000; exit}' "/proc/$pid/smaps_rollup" || true
fi
# 50 MB means 50,000,000 bytes rather than 50 MiB.
if [ "$((rss_kib * 1024))" -gt 50000000 ]; then
    echo "OVER 50 MB RSS target. Share this output and your desktop/GTK4 version."
    exit 1
fi
echo 'PASS: under 50 MB RSS in this idle sample.'
