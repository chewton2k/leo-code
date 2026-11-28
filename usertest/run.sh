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

# Quit must leave no agent process behind.
agent_pids() {
  ps -Eww -axo pid=,stat=,command= | awk -v dir="$work/data" '
    $2 !~ /^Z/ && index($0 " ", " LEO_DATA_DIR=" dir " ") { printf "%s ", $1 }
  '
}
leaked=0
: > "$out/processes.txt"
check_agents() {
  local alive
  alive=$(agent_pids)
  if [[ -n $alive ]]; then
    sleep 1
    alive=$(agent_pids)
  fi
  echo "$1 agent processes after quit: ${alive:-none}" | tee -a "$out/processes.txt"
  if [[ -n $alive ]]; then
    leaked=1
    kill -KILL $alive 2>/dev/null || true
  fi
}

LEO_DATA_DIR="$work/data" LEO_SCRIPT="$work/steps.txt" LEO_REPORT_DIR="$out/run1" LEO_SIZE=1280x820 "$bin" 2> "$out/run1.log" || true
check_agents run1

LEO_DATA_DIR="$work/data" LEO_SCRIPT=usertest/relaunch.txt LEO_REPORT_DIR="$out/run2" LEO_SIZE=1280x820 "$bin" 2> "$out/run2.log" || true
check_agents run2

cp -R "$project" "$out/todo-app"
rm -rf "$out/todo-app/.git"
for f in "$out"/run*/*.ppm; do [[ -f $f ]] && sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null && rm "$f"; done
cat "$out/run1/report.md" "$out/run2/report.md"
((leaked == 0)) && ! grep -q "FAIL" "$out/run1/report.md" "$out/run2/report.md"
