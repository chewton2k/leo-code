#!/bin/bash
# Runs every usertest/ut*.txt scenario on its own fresh repository and data folder, then prints one
# pass/fail line per scenario. A scenario with a matching .relaunch script is relaunched on the same data.
# Usage: usertest/run-all.sh <report-dir>   (LEO_BIN overrides the binary)
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
out=${1:?report dir}
bin=${LEO_BIN:-target/release/leo-code}
[[ -x $bin ]] || { echo "Build first: cargo build --release" >&2; exit 1; }
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
for script in usertest/ut*.txt; do
  name=$(basename "$script" .txt)
  project="$work/$name/project" data="$work/$name/data" rep="$out/$name"
  mkdir -p "$project" "$rep" && git -C "$project" init -q && git -C "$project" commit -q --allow-empty -m "Start"
  sed "s#PROJECT#$project#" "$script" > "$work/$name/steps.txt"
  LEO_DATA_DIR="$data" LEO_SCRIPT="$work/$name/steps.txt" LEO_REPORT_DIR="$rep/run1" LEO_SIZE=1280x820 "$bin" 2> "$rep/run1.log" || true
  reports=("$rep/run1/report.md")
  if [[ -f usertest/$name.relaunch ]]; then
    LEO_DATA_DIR="$data" LEO_SCRIPT="usertest/$name.relaunch" LEO_REPORT_DIR="$rep/run2" LEO_SIZE=1280x820 "$bin" 2> "$rep/run2.log" || true
    reports+=("$rep/run2/report.md")
  fi
  for f in "$rep"/run*/*.ppm; do [[ -f $f ]] && sips -s format png "$f" --out "${f%.ppm}.png" >/dev/null && rm "$f"; done
  # A missing report means the app died before the script finished.
  ok=1
  for r in "${reports[@]}"; do
    grep -qs ' steps, ' "$r" && ! grep -q '| FAIL' "$r" || ok=0
  done
  if ((ok)); then echo "PASS $name"; else echo "FAIL $name ($rep)"; failed=1; fi
done
exit $failed
