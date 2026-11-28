#!/usr/bin/env bash
# Measures first-frame time, RSS and footprint of the release binary (macOS). No agent turns, no network.
# Usage: scripts/measure.sh   (after `cargo build --release`)
set -euo pipefail

BIN="${BIN:-target/release/leo-code}"
RUNS=5
[ -x "$BIN" ] || { echo "missing $BIN; run cargo build --release first" >&2; exit 1; }

DIR=$(mktemp -d)
PID=""
cleanup() {
  [ -n "$PID" ] && kill "$PID" 2>/dev/null && wait "$PID" 2>/dev/null || true
  rm -rf "$DIR"
}
trap cleanup EXIT

median() { sort -n | awk '{a[NR]=$1} END{if(NR==0)print "n/a"; else print (NR%2)?a[(NR+1)/2]:(a[NR/2]+a[NR/2+1])/2}'; }

echo "Hardware: $(sysctl -n machdep.cpu.brand_string), macOS $(sw_vers -productVersion), $(( $(sysctl -n hw.memsize) / 1073741824 )) GB memory"
echo
echo "| run | first frame ms | RSS MB | footprint |"
echo "|---|---|---|---|"
FF=(); RSS=()
for i in $(seq "$RUNS"); do
  ERR="$DIR/err.$i"
  T0=$(perl -MTime::HiRes=time -e 'printf "%d", time*1e9')
  LEO_T0="$T0" LEO_DATA_DIR="$DIR/data" "$BIN" 2>"$ERR" >/dev/null &
  PID=$!
  sleep 3
  ff=$(sed -n 's/^leo: first frame \([0-9.]*\) ms.*/\1/p' "$ERR" | head -1)
  rss=$(ps -o rss= -p "$PID" | awk '{printf "%.1f", $1/1024}')
  fp=$(footprint "$PID" 2>/dev/null | grep -o 'Footprint: [0-9.]* [KMG]B' | head -1 | sed 's/Footprint: //' || true)
  kill "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
  PID=""
  echo "| $i | ${ff:-n/a} | ${rss:-n/a} | ${fp:-n/a} |"
  [ -n "$ff" ] && FF+=("$ff")
  [ -n "$rss" ] && RSS+=("$rss")
done
echo
echo "Median first frame: $(printf '%s\n' ${FF[@]+"${FF[@]}"} | median) ms"
echo "Median RSS: $(printf '%s\n' ${RSS[@]+"${RSS[@]}"} | median) MB"
