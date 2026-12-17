#!/bin/bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
bin=${LEO_BIN:-target/debug/leo-code}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/project/src"
printf 'pub fn workspace_probe() {}\n' > "$work/project/src/probe.rs"
git -C "$work/project" init -q
git -C "$work/project" add src/probe.rs
cat > "$work/steps" <<STEPS
open $work/project
sleep 0.4
key cmd+n
sleep 0.2
type Inspect
key cmd+p
wait results 10
type probe.rs
wait results 10
shot files
key enter
expect-draft Inspect @src/probe.rs
key cmd+shift+o
sleep 0.2
type workspace_probe
wait results 10
shot symbols
key enter
expect-draft workspace_probe at line 1
key cmd+shift+a
shot agents
key cmd+shift+a
key cmd+d
shot changes
key cmd+k
shot commands
key esc
expect-draft Inspect @src/probe.rs
expect-draft workspace_probe at line 1
quit
STEPS
export LEO_NO_UPDATE=1 LEO_DATA_DIR="$work/data" LEO_SCRIPT="$work/steps"
export LEO_REPORT_DIR="${1:-$work/report}" LEO_SIZE="${LEO_SIZE:-1120x760}"
if [[ -e "$LEO_REPORT_DIR/report.md" ]]; then
    echo "Choose a fresh report directory" >&2
    exit 1
fi
export LEO_T0=$(python3 -c 'import time; print(time.time_ns())')
python3 -c 'import subprocess, sys; subprocess.run([sys.argv[1]], check=True, timeout=60)' "$bin"
grep -q 'steps, 0 failed,' "$LEO_REPORT_DIR/report.md"
