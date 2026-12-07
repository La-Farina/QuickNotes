#!/usr/bin/env bash
# QUICKNOTES_GDK_V4_PROFILE: compare GDK_DISABLE combinations without altering app.
# Usage: ./scripts/profile-graphics-memory.sh [--apply-best]
# Optionally saves a >=1 MB improvement in the unified TOML config, with backup.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
BIN="${QUICKNOTES_BINARY:-$PWD/target/release/quicknotes}"
apply=0
if [[ "${1:-}" == '--apply-best' && $# -eq 1 ]]; then
    apply=1
elif [[ $# -ne 0 ]]; then
    echo 'Usage: ./scripts/profile-graphics-memory.sh [--apply-best]' >&2
    exit 2
fi
if [[ ! -x "$BIN" ]]; then
    echo 'Release binary missing; run cargo build --release first.' >&2
    exit 2
fi
if [[ src/main.rs -nt "$BIN" || Cargo.toml -nt "$BIN" ]] || \
   find src -type f -name '*.rs' -newer "$BIN" -print -quit | grep -q .; then
    echo 'Source is newer than release binary; run cargo build --release first.' >&2
    exit 2
fi
[[ -r /proc/self/smaps_rollup ]] || { echo 'Linux /proc/smaps_rollup required.' >&2; exit 2; }
command -v python3 >/dev/null || { echo 'python3 required.' >&2; exit 2; }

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

# These tokens are documented by GTK4's GDK_DISABLE interface. GTK 4.22.5
# supports them; renderer remains Cairo throughout.
labels=(baseline no-vulkan no-gl-vulkan no-graphics no-graphics-egl no-graphics-offload)
flags=('' 'vulkan' 'gl,vulkan' 'gl,vulkan,dmabuf' 'gl,vulkan,dmabuf,egl,glx' 'gl,vulkan,dmabuf,offload')

printf 'QuickNotes GTK4 graphics-memory test (Cairo + tuned glibc)\n'
printf 'Profiles the real editor after ~4 seconds per option.\n'
printf 'Please close other QuickNotes instances first.\n\n'
printf '%-21s %9s %9s %9s %11s\n' 'GDK features disabled' 'RSS MB' 'PSS MB' 'LLVM MB' 'Gallium MB'
printf '%s\n' '---------------------------------------------------------------------'
best_rss=999999999
best_index=-1
baseline_rss=''
for i in "${!labels[@]}"; do
    label="${labels[$i]}"
    flag="${flags[$i]}"
    LOG="$TMP/$i.log"
    env GSK_RENDERER=cairo GDK_DISABLE="$flag" \
        MALLOC_ARENA_MAX=2 MALLOC_TRIM_THRESHOLD_=65536 QUICKNOTES_NON_UNIQUE=1 \
        "$BIN" >"$LOG" 2>&1 &
    CURRENT_PID=$!
    sleep 4
    if [[ ! -r "/proc/$CURRENT_PID/smaps_rollup" ]]; then
        printf '%-21s %9s\n' "$label" 'FAILED'
        sed -n '1,5p' "$LOG" >&2 || true
        wait "$CURRENT_PID" 2>/dev/null || true
        CURRENT_PID=''
        continue
    fi
    if ! read -r rss pss llvm gallium < <(python3 - "$CURRENT_PID" <<'PY_METRICS'
from pathlib import Path
import re
import sys
pid = sys.argv[1]
rollup = (Path('/proc') / pid / 'smaps_rollup').read_text()
values = {}
for line in rollup.splitlines():
    if line.startswith('Rss:') or line.startswith('Pss:'):
        key, value, *_ = line.split()
        values[key[:-1]] = int(value)
lib = {'llvm': 0, 'gallium': 0}
path = ''
header = re.compile(r'^[0-9a-f]+-[0-9a-f]+\s')
for line in (Path('/proc') / pid / 'smaps').open(errors='replace'):
    if header.match(line):
        parts = line.split(maxsplit=5)
        path = parts[5].lower() if len(parts) >= 6 else ''
    elif line.startswith('Rss:'):
        amount = int(line.split()[1])
        if 'libllvm' in path:
            lib['llvm'] += amount
        elif 'libgallium' in path:
            lib['gallium'] += amount
print(values.get('Rss', 0), values.get('Pss', 0), lib['llvm'], lib['gallium'])
PY_METRICS
    ); then
        printf '%-21s %9s\n' "$label" 'NO DATA'
    elif [[ -z "${rss:-}" || "$rss" -eq 0 ]]; then
        printf '%-21s %9s\n' "$label" 'NO DATA'
    else
        awk -v label="$label" -v r="$rss" -v p="$pss" -v l="$llvm" -v g="$gallium" \
            'BEGIN {printf "%-21s %9.2f %9.2f %9.2f %11.2f\n", label, r*1024/1e6, p*1024/1e6, l*1024/1e6, g*1024/1e6}'
        if [[ "$label" == 'baseline' ]]; then
            baseline_rss=$rss
        fi
        if (( rss < best_rss )); then
            best_rss=$rss
            best_index=$i
        fi
    fi
    kill "$CURRENT_PID" 2>/dev/null || true
    wait "$CURRENT_PID" 2>/dev/null || true
    CURRENT_PID=''
    sleep 1
done

if [[ -z "$baseline_rss" || "$best_index" -lt 0 ]]; then
    echo 'The baseline failed; no settings changed.' >&2
    exit 1
fi
best_label="${labels[$best_index]}"
best_flags="${flags[$best_index]}"
best_mb="$(awk -v v="$best_rss" 'BEGIN {printf "%.2f", v*1024/1e6}')"
saved_mb="$(awk -v a="$baseline_rss" -v b="$best_rss" 'BEGIN {printf "%.2f", (a-b)*1024/1e6}')"
printf '\nLowest idle RSS: %s MB (%s; saved %s MB against baseline).\n' "$best_mb" "$best_label" "$saved_mb"
if (( best_rss * 1024 <= 50000000 )); then
    echo 'PASS: observed idle RSS <= 50 MB (not a peak-memory guarantee).'
else
    echo 'Still over 50 MB RSS; GTK4 / graphics drivers may set the floor.'
fi

if (( apply )); then
    if (( best_index == 0 || baseline_rss - best_rss < 977 )); then
        echo 'No >=1 MB improvement; unified config left unchanged.'
    else
        CFG="${XDG_CONFIG_HOME:-$HOME/.config}/quicknotes/config.toml"
        if [[ ! -f "$CFG" ]]; then
            echo "No config at $CFG; launch QuickNotes once to create it." >&2
            exit 1
        fi
        BK="$(dirname "$CFG")/.quicknotes-config-before-gdk-v4-$(date +%Y%m%d-%H%M%S)-$$.bak"
        cp -p "$CFG" "$BK"
        python3 - "$CFG" "$best_flags" <<'PY_CONFIG'
import os
import re
import sys
import tempfile
from pathlib import Path
path = Path(sys.argv[1])
flags = sys.argv[2]
original = path.read_text()
lines = original.splitlines(keepends=True)
header = re.compile(r'^\s*\[([^]]+)\]\s*(?:#.*)?$')
key = re.compile(r'^\s*gdk_disable\s*=')
output = []
in_perf = False
had_perf = False
had_key = False
for line in lines:
    match = header.match(line.rstrip('\r\n'))
    if match:
        if in_perf and not had_key:
            output.append(f'gdk_disable = "{flags}"\n')
            had_key = True
        in_perf = (match.group(1).strip() == 'performance')
        if in_perf:
            had_perf = True
    if in_perf and key.match(line):
        line = f'gdk_disable = "{flags}"\n'
        had_key = True
    output.append(line)
if in_perf and not had_key:
    output.append(f'gdk_disable = "{flags}"\n')
if not had_perf:
    output.append(f'\n[performance]\ngdk_disable = "{flags}"\n')
updated = ''.join(output)
if updated != original:
    fd, tmp = tempfile.mkstemp(prefix='.quicknotes-gdk-v4-', dir=path.parent, text=True)
    try:
        with os.fdopen(fd, 'w') as stream:
            stream.write(updated)
        os.chmod(tmp, path.stat().st_mode & 0o777)
        os.replace(tmp, path)
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)
print('Updated only [performance].gdk_disable:', flags)
PY_CONFIG
        echo "Config backup: $BK"
        echo 'Restart QuickNotes normally and remeasure with ./scripts/measure-memory.sh.'
    fi
fi
printf '\nGraphics/GL-dependent plugin widgets may not work with GPU features disabled.\n'
printf 'Samples are idle RSS snapshots, not a process-wide 50 MB cap.\n'
