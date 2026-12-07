#!/usr/bin/env bash
# Profile this existing QuickNotes binary with GTK4 renderers and glibc tuning.
# Usage: ./scripts/profile-memory.sh [--apply-best] [--all]
# --apply-best stores the lowest measured renderer in unified config.toml.
# --all also tries Vulkan (some systems do not support it).
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
BIN="${QUICKNOTES_BINARY:-$PWD/target/release/quicknotes}"
if [[ ! -x "$BIN" ]]; then
    echo "Build first: cargo build --release" >&2
    exit 2
fi
if [[ ! -d /proc ]]; then
    echo "This profiler requires Linux /proc" >&2
    exit 2
fi

apply=0
all=0
for arg in "$@"; do
    case "$arg" in
        --apply-best) apply=1 ;;
        --all) all=1 ;;
        *) echo "Unknown option: $arg" >&2; exit 2 ;;
    esac
done

TMP="$(mktemp -d)"
CURRENT_PID=''
cleanup() {
    if [[ -n "$CURRENT_PID" ]]; then
        kill "$CURRENT_PID" 2>/dev/null || true
        wait "$CURRENT_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP"
}
trap cleanup EXIT INT TERM

renderers=(cairo gl)
if (( all )); then renderers+=(vulkan); fi
printf 'QuickNotes GTK4 renderer / allocator test (RSS is the target)\n'
printf 'Close other QuickNotes windows before running this test.\n\n'
printf '%-9s %-10s %10s %10s %10s\n' Renderer Allocator RSS_MB PSS_MB Private_MB
printf '%s\n' '-----------------------------------------------------------'

best_rss=999999999
best_renderer=''
best_allocator=''
for renderer in "${renderers[@]}"; do
    for allocator in normal tuned; do
        LOG="$TMP/${renderer}-${allocator}.log"
        if [[ "$allocator" == tuned ]]; then
            GSK_RENDERER="$renderer" MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 "$BIN" >"$LOG" 2>&1 &
        else
            GSK_RENDERER="$renderer" "$BIN" >"$LOG" 2>&1 &
        fi
        CURRENT_PID=$!
        sleep 4
        if [[ ! -r "/proc/$CURRENT_PID/status" ]]; then
            printf '%-9s %-10s %10s\n' "$renderer" "$allocator" 'FAILED'
            sed -n '1,5p' "$LOG" >&2 || true
            wait "$CURRENT_PID" 2>/dev/null || true
            CURRENT_PID=''
            continue
        fi
        rss=$(awk '/^VmRSS:/ { print $2; exit }' "/proc/$CURRENT_PID/status")
        pss=0
        private=0
        if [[ -r "/proc/$CURRENT_PID/smaps_rollup" ]]; then
            read -r pss private < <(awk '
                /^Pss:/ {p=$2}
                /^Private_Clean:/ {c=$2}
                /^Private_Dirty:/ {d=$2}
                END { print p+0, c+d }' "/proc/$CURRENT_PID/smaps_rollup")
        fi
        if [[ -z "$rss" || "$rss" == 0 ]]; then
            printf '%-9s %-10s %10s\n' "$renderer" "$allocator" 'NO DATA'
        else
            awk -v r="$renderer" -v a="$allocator" -v rss="$rss" -v pss="$pss" -v p="$private" \
                'BEGIN { printf "%-9s %-10s %10.2f %10.2f %10.2f\n", r, a, rss*1024/1000000, pss*1024/1000000, p*1024/1000000 }'
            if (( rss < best_rss )); then
                best_rss=$rss
                best_renderer=$renderer
                best_allocator=$allocator
            fi
        fi
        kill "$CURRENT_PID" 2>/dev/null || true
        wait "$CURRENT_PID" 2>/dev/null || true
        CURRENT_PID=''
        sleep 1
    done
done

if [[ -z "$best_renderer" ]]; then
    echo 'All launches failed. Is QuickNotes already running? Check GTK_DISPLAY / WAYLAND_DISPLAY.' >&2
    exit 1
fi
best_mb=$(awk -v kib="$best_rss" 'BEGIN {printf "%.2f", kib*1024/1000000}')
printf '\nLowest idle RSS observed: %s MB (%s renderer, %s allocator).\n' "$best_mb" "$best_renderer" "$best_allocator"
if (( best_rss * 1024 <= 50000000 )); then
    echo 'PASS: lowest idle sample was under 50 MB RSS.'
else
    echo 'Still above 50 MB RSS. GTK4 / GDK / fonts / loaded libraries may set the floor.'
fi

if (( apply )); then
    CFG="${XDG_CONFIG_HOME:-$HOME/.config}/quicknotes/config.toml"
    if [[ ! -f "$CFG" ]]; then
        echo "No config file found at $CFG; run QuickNotes once to create it." >&2
        exit 1
    fi
    backup="$(mktemp "$CFG.before-renderer-profile-XXXXXXXX.bak")"
    cp -p "$CFG" "$backup"
    python3 - "$CFG" "$best_renderer" <<'PY_CONFIG'
import os, re, sys, tempfile
from pathlib import Path
p = Path(sys.argv[1])
renderer = sys.argv[2]
original = p.read_text()
lines = original.splitlines(keepends=True)
header = re.compile(r'^\s*\[([^]]+)\]\s*(?:#.*)?$')
new_lines = []
inside = False
had_section = False
had_key = False
for line in lines:
    m = header.match(line.rstrip('\r\n'))
    if m:
        if inside and not had_key:
            new_lines.append(f'renderer = "{renderer}"\n')
        inside = m.group(1).strip() == 'performance'
        had_section |= inside
    if inside and re.match(r'^\s*renderer\s*=', line):
        line = f'renderer = "{renderer}"\n'
        had_key = True
    new_lines.append(line)
if inside and not had_key:
    new_lines.append(f'renderer = "{renderer}"\n')
if not had_section:
    new_lines.append(f'\n[performance]\nrenderer = "{renderer}"\n')
updated = ''.join(new_lines)
if updated != original:
    fd, tmp = tempfile.mkstemp(prefix='.quicknotes-renderer-', dir=p.parent, text=True)
    try:
        with os.fdopen(fd, 'w') as f: f.write(updated)
        os.chmod(tmp, p.stat().st_mode & 0o777)
        os.replace(tmp, p)
    finally:
        if os.path.exists(tmp): os.unlink(tmp)
print(f'Updated renderer in {p} (other settings and plugin choices preserved).')
PY_CONFIG
    if [[ "$best_allocator" == tuned ]]; then
        echo "The tuned result also used MALLOC_ARENA_MAX=2 and MALLOC_TRIM_THRESHOLD_=65536."
        echo 'To reproduce that allocator variant, use:'
        echo '  MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 ./target/release/quicknotes'
        echo 'The renderer alone may not reproduce the same number.'
    fi
fi

echo 'These are idle 4-second samples, NOT a peak-RSS guarantee or a hard 50 MB cap.'
