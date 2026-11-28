#!/bin/bash
# Runs the v1 user test against the release build: a scripted user drives the real UI to build
# a small app in a fresh repository, then leo is relaunched to check that history survives.
# Usage: usertest/run.sh <report-dir>
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
out=${1:?report dir}
bin=${LEO_BIN:-target/release/leo-code}
[[ -x $bin ]] || { echo "Build first: cargo build --release" >&2; exit 1; }
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
project="$work/todo-app"
mkdir -p "$project" && git -C "$project" init -q && git -C "$project" commit -q --allow-empty -m "Start"
sed "s#PROJECT#$project#" usertest/build-todo-app.txt > "$work/steps.txt"

LEO_DATA_DIR="$work/data" LEO_SCRIPT="$work/steps.txt" LEO_REPORT_DIR="$out/run1" LEO_SIZE=1280x820 "$bin" 2> "$out/run1.log" || true

# Quit must leave no agent process behind.
leftover=$(python3 -c "import json;print(' '.join(str(p[0]) for p in json.load(open('$work/data/state.json')).get('procs',[])))")
alive=""
for pid in $leftover; do ps -p "$pid" >/dev/null 2>&1 && alive+="$pid "; done
echo "recorded agent processes after quit: '${leftover}' alive: '${alive}'" | tee "$out/processes.txt"

LEO_DATA_DIR="$work/data" LEO_SCRIPT=usertest/relaunch.txt LEO_REPORT_DIR="$out/run2" LEO_SIZE=1280x820 "$bin" 2> "$out/run2.log" || true

cp -R "$project" "$out/todo-app"
rm -rf "$out/todo-app/.git"
for f in "$out"/run*/*.ppm; do sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null && rm "$f"; done
cat "$out/run1/report.md" "$out/run2/report.md"
[[ -z $alive ]] && ! grep -q "FAIL" "$out/run1/report.md" "$out/run2/report.md"
