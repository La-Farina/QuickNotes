#!/usr/bin/env bash
# Compare the GTK4 base window, GtkTextView, and real QuickNotes on Gentoo.
# A diagnosis, not a 50 MB cap or a guarantee of savings.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
BIN="${QUICKNOTES_BINARY:-$PWD/target/release/quicknotes}"
# QUICKNOTES_STALE_BINARY_GUARD: avoid profiling a stale release executable.
if [[ -x "$BIN" ]]; then
    if [[ src/main.rs -nt "$BIN" || Cargo.toml -nt "$BIN" ]] || \
       find src -type f -name '*.rs' -newer "$BIN" -print -quit | grep -q .; then
        echo "QuickNotes source is newer than $BIN; run cargo build --release first." >&2
        exit 2
    fi
fi
if [[ ! -x "$BIN" ]]; then
    echo "Build first: cargo build --release" >&2
    exit 2
fi
[[ -r /proc/self/smaps_rollup ]] || { echo 'Requires Linux /proc/smaps_rollup' >&2; exit 2; }
command -v python3 >/dev/null || { echo 'python3 required' >&2; exit 2; }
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

printf 'QuickNotes native GTK4 memory breakdown (Cairo + tuned glibc, ~4s idle)\n'
printf 'Close all other QuickNotes windows before running this test.\n\n'
if command -v pkg-config >/dev/null; then
    pkg-config --modversion gtk4 2>/dev/null | sed 's/^/GTK4: /' || true
fi
printf 'Desktop: %s (%s)\n\n' "${XDG_CURRENT_DESKTOP:-unknown}" "${XDG_SESSION_TYPE:-unknown}"
printf '%-19s %10s %10s %10s\n' 'Process' 'RSS_MB' 'PSS_MB' 'Private_MB'
printf '%s\n' '---------------------------------------------------------'

rss_window=''
rss_textview=''
rss_no_plugins=''
rss_full=''
rss_nonunique=''
for mode in window textview editor-no-plugins editor editor-nonunique; do
    LOG="$TMP/$mode.log"
    case "$mode" in
        window|textview)
            env GSK_RENDERER=cairo MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 \
                "$BIN" --memory-probe "$mode" >"$LOG" 2>&1 & ;;
        editor-no-plugins)
            env GSK_RENDERER=cairo MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 \
                QUICKNOTES_DISABLE_PLUGINS=1 QUICKNOTES_NON_UNIQUE=1 \
                "$BIN" >"$LOG" 2>&1 & ;;
        editor-nonunique)
            env GSK_RENDERER=cairo MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 \
                QUICKNOTES_NON_UNIQUE=1 "$BIN" >"$LOG" 2>&1 & ;;
        editor)
            env GSK_RENDERER=cairo MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 \
                "$BIN" >"$LOG" 2>&1 & ;;
    esac
    CURRENT_PID=$!
    sleep 4
    if [[ ! -r "/proc/$CURRENT_PID/smaps_rollup" ]]; then
        printf '%-19s FAILED (exited)\n' "$mode"
        sed -n '1,12p' "$LOG" >&2 || true
        wait "$CURRENT_PID" 2>/dev/null || true
        CURRENT_PID=''
        continue
    fi
    read -r rss pss private < <(awk '
        /^Rss:/ {r=$2}
        /^Pss:/ {p=$2}
        /^Private_Clean:/ {c=$2}
        /^Private_Dirty:/ {d=$2}
        END {print r+0, p+0, c+d}' "/proc/$CURRENT_PID/smaps_rollup")
    awk -v mode="$mode" -v r="$rss" -v p="$pss" -v pr="$private" \
        'BEGIN {printf "%-19s %10.2f %10.2f %10.2f\n", mode, r*1024/1000000, p*1024/1000000, pr*1024/1000000}'
    case "$mode" in
        window) rss_window=$rss ;;
        textview) rss_textview=$rss ;;
        editor-no-plugins) rss_no_plugins=$rss ;;
        editor) rss_full=$rss ;;
        editor-nonunique) rss_nonunique=$rss ;;
    esac
    if [[ "$mode" == editor ]]; then
        echo
        echo 'Top resident mappings in normal QuickNotes:'
        python3 - "$CURRENT_PID" <<'PY_MAP'
import collections, re, sys
from pathlib import Path
pid = sys.argv[1]
path = Path('/proc') / pid / 'smaps'
if not path.exists():
    print('smaps unavailable')
    sys.exit(0)
groups = collections.defaultdict(lambda: [0, 0, 0])
header = re.compile(r'^[0-9a-f]+-[0-9a-f]+\s+\S+\s+\S+\s+\S+\s+\d+\s*(.*)$')
key = '[unknown]'
for line in path.open(errors='replace'):
    m = header.match(line)
    if m:
        key = m.group(1).strip() or '[anonymous]'
        if key.startswith('/'): key = key.split(' (deleted)')[0]
    elif line.startswith('Rss:'):
        groups[key][0] += int(line.split()[1])
    elif line.startswith('Pss:'):
        groups[key][1] += int(line.split()[1])
    elif line.startswith('Private_Clean:') or line.startswith('Private_Dirty:'):
        groups[key][2] += int(line.split()[1])
print('  RSS MB  PSS MB  Private MB   Mapping')
for key, (r, p, q) in sorted(groups.items(), key=lambda kv: kv[1][0], reverse=True)[:12]:
    print(f'  {r*1024/1e6:6.2f}  {p*1024/1e6:6.2f}  {q*1024/1e6:10.2f}   {key}')
PY_MAP
        echo
    fi
    kill "$CURRENT_PID" 2>/dev/null || true
    wait "$CURRENT_PID" 2>/dev/null || true
    CURRENT_PID=''
    sleep 1
done

echo 'Interpretation (all differences are idle RSS):'
if [[ -n "$rss_window" && -n "$rss_textview" ]]; then
    awk -v w="$rss_window" -v t="$rss_textview" \
        'BEGIN {printf "  GTK4 text view + scroll container adds %.2f MB above bare window.\n", (t-w)*1024/1e6}'
fi
if [[ -n "$rss_textview" && -n "$rss_no_plugins" ]]; then
    awk -v t="$rss_textview" -v n="$rss_no_plugins" \
        'BEGIN {printf "  QuickNotes UI/core adds %.2f MB above text-view baseline.\n", (n-t)*1024/1e6}'
fi
if [[ -n "$rss_no_plugins" && -n "$rss_nonunique" ]]; then
    awk -v n="$rss_no_plugins" -v f="$rss_nonunique" \
        'BEGIN {printf "  Enabled plugins add %.2f MB in this non-unique-mode comparison.\n", (f-n)*1024/1e6}'
fi
if [[ -n "$rss_full" && -n "$rss_nonunique" ]]; then
    awk -v f="$rss_full" -v n="$rss_nonunique" \
        'BEGIN {printf "  Single-instance registration difference: %.2f MB (positive = non-unique saves).\n", (f-n)*1024/1e6}'
fi
if [[ -n "$rss_window" ]]; then
    awk -v w="$rss_window" 'BEGIN {if (w*1024 > 50000000) print "  WARNING: The bare GTK4 window itself is over 50 MB RSS."}'
fi
printf '\nThese are sampled process RSS figures; no 50 MB hard cap is enforced.\n'
