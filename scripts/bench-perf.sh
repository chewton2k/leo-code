#!/usr/bin/env bash
# Measures leo's release build the way desktop apps are usually compared on macOS, without sudo:
# first frame (cold-ish and warm), idle RSS and phys_footprint, idle CPU and wakeups, memory with a
# 3,000-message thread open, and binary size. Optionally sums another app's process tree for comparison.
# Usage: scripts/bench-perf.sh [other app name substring, e.g. "T3 Code"]
set -euo pipefail

BIN="${BIN:-target/release/leo-code}"
RUNS="${RUNS:-7}"
[ -x "$BIN" ] || { echo "missing $BIN; run cargo build --release first" >&2; exit 1; }

DIR=$(mktemp -d)
PID=""
cleanup() {
  [ -n "$PID" ] && kill "$PID" 2>/dev/null && wait "$PID" 2>/dev/null || true
  rm -rf "$DIR"
}
trap cleanup EXIT

median() { sort -n | awk 'NF{a[++n]=$1} END{if(n==0)print "n/a"; else print (n%2)?a[(n+1)/2]:(a[n/2]+a[n/2+1])/2}'; }
now_ns() { perl -MTime::HiRes=time -e 'printf "%d", time*1e9'; }
footprint_mb() { footprint "$1" 2>/dev/null | sed -n 's/.*Footprint: \([0-9.]*\) \([KMG]B\).*/\1 \2/p' | head -1 | awk '{v=$1; if ($2=="KB") v/=1024; if ($2=="GB") v*=1024; printf "%.1f", v}'; }
rss_mb() { ps -o rss= -p "$1" | awk '{printf "%.1f", $1/1024}'; }

# Start leo on a data dir and wait for its first frame; sets PID and FFMS (no subshell, so PID survives).
launch() {
  local data=$1 err=$2
  local t0; t0=$(now_ns)
  LEO_T0="$t0" LEO_DATA_DIR="$data" "$BIN" 2>"$err" >/dev/null &
  PID=$!
  for _ in $(seq 100); do
    grep -q "first frame" "$err" 2>/dev/null && break
    sleep 0.05
  done
  FFMS=$(sed -n 's/^leo: first frame \([0-9.]*\) ms.*/\1/p' "$err" | head -1)
}
stop() { kill "$PID" 2>/dev/null || true; wait "$PID" 2>/dev/null || true; PID=""; }

echo "Hardware: $(sysctl -n machdep.cpu.brand_string), macOS $(sw_vers -productVersion), $(( $(sysctl -n hw.memsize) / 1073741824 )) GB"
echo "Binary: $(stat -f %z "$BIN" | awk '{printf "%.1f MB", $1/1048576}')"
echo

# First frame: the first run after a fresh build is the cold-ish one; the rest are warm.
WARM_FF=(); IDLE_RSS=(); IDLE_FP=()
for i in $(seq "$RUNS"); do
  launch "$DIR/empty$i" "$DIR/err$i"; ff=$FFMS
  sleep 3
  IDLE_RSS+=("$(rss_mb "$PID")"); IDLE_FP+=("$(footprint_mb "$PID")")
  if [ "$i" -eq 1 ]; then
    echo "first run (cold-ish) first frame: ${ff:-n/a} ms"
    # Idle cost over 10 s with nothing happening: CPU % and idle wakeups per second.
    top -l 11 -s 1 -pid "$PID" -stats pid,cpu,idlew 2>/dev/null | awk -v p="$PID" '$1==p {n++; if (n>1) {c+=$2; w+=$3}} END{printf "idle CPU %.2f%%, idle wakeups %.1f/s (10 s)\n", c/(n-1), w/(n-1)}'
  elif [ -n "$ff" ]; then
    WARM_FF+=("$ff")
  fi
  stop
done
echo "warm first frame median of ${#WARM_FF[@]}: $(printf '%s\n' ${WARM_FF[@]+"${WARM_FF[@]}"} | median) ms"
echo "idle RSS median: $(printf '%s\n' "${IDLE_RSS[@]}" | median) MB, phys_footprint median: $(printf '%s\n' "${IDLE_FP[@]}" | median) MB"

# A long thread open: 3,000 messages with markdown and code blocks.
mkdir -p "$DIR/long/threads"
python3 - "$DIR/long" "$PWD" <<'PY'
import json, sys, uuid
root, repo = sys.argv[1], sys.argv[2]
t = {"id": "t1", "name": "🐙 octopus", "project": "p1", "parent": None, "title": "Long thread", "provider": "claude",
     "model": "claude-opus-5-5", "effort": "high", "status": "Idle", "session": None, "depth": 0, "final_text": None,
     "usage": {"input": 0, "cached": 0, "output": 0, "turns": 0}}
json.dump({"projects": [{"id": "p1", "name": "repo", "path": repo}], "threads": [t]}, open(f"{root}/state.json", "w"))
with open(f"{root}/threads/t1.jsonl", "w") as out:
    for n in range(1500):
        out.write(json.dumps({"id": str(uuid.uuid4()), "kind": "User", "text": f"Message {n}", "detail": "", "done": True}) + "\n")
        out.write(json.dumps({"id": str(uuid.uuid4()), "kind": "Assistant", "text": f"Reply {n}.\n\n- one `x_{n}`\n- two\n\n```rust\nfn f{n}() {{}}\n```", "detail": "", "done": True}) + "\n")
PY
launch "$DIR/long" "$DIR/errlong"
sleep 4
echo "3,000-message thread open: RSS $(rss_mb "$PID") MB, phys_footprint $(footprint_mb "$PID") MB"
stop

# Another app's whole process tree (Electron helpers included), if it is running.
if [ -n "${1:-}" ]; then
  pids=$(ps -axo pid=,comm= | { grep -F -- "$1" || [ "$?" -eq 1 ]; } | awk '{print $1}')
  if [ -n "$pids" ]; then
    rss=0; fp=0; n=0
    for p in $pids; do
      r=$(ps -o rss= -p "$p" 2>/dev/null || echo 0); rss=$((rss + ${r:-0}))
      f=$(footprint_mb "$p"); fp=$(awk -v a="$fp" -v b="${f:-0}" 'BEGIN{print a+b}'); n=$((n+1))
    done
    echo "$1 (running, $n processes): RSS $((rss/1024)) MB, phys_footprint ${fp} MB"
  else
    echo "$1: not running"
  fi
fi
