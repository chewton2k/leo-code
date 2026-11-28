#!/usr/bin/env bash
# MCP result-share benchmark: tasks a,b,c x arms (tool search on / off) x 3 reps on Haiku.
# Usage: bench/run.sh   (writes bench/results.csv; bench/results.md is written by hand from it)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
MODEL=claude-haiku-5-5
REPS=${REPS:-3}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
csv="$here/results.csv"
echo "task,arm,rep,input_tokens,cache_read_input_tokens,cache_creation_input_tokens,output_tokens,total_cost_usd,num_turns,mcp_calls,mcp_result_bytes,ok,is_error,reply" > "$csv"

# ground truth from the fixture itself (python -I: no ambient imports)
truth=$(python3 -I - "$here/fake_mcp.py" <<'PY'
import sys, io, json, importlib.util
sys.stdin = io.StringIO("")
s = importlib.util.spec_from_file_location("f", sys.argv[1]); m = importlib.util.module_from_spec(s); s.loader.exec_module(m)
a = [i["id"] for i in m.ISSUES if i["status"] == "open" and "timeout" in (i["title"] + i["body"]).lower()]
b = [i["id"] for i in m.ISSUES[:20] if i["priority"] == "high"]
print(json.dumps({"a": a, "b": b}))
PY
)

fails=0
for task in a b c; do for rep in $(seq "$REPS"); do for arm in 1 2; do
  [ "$task" = c ] && [ "$rep" -gt 2 ] && continue  # cap at 18 invocations incl. one manual smoke call
  d="$work/$task-$arm-$rep"; mkdir -p "$d"
  cat > "$d/mcp.json" <<JSON
{"mcpServers":{"tracker":{"command":"python3","args":["$here/fake_mcp.py"],"env":{"FAKE_MCP_LOG":"$d/calls.log"}}}}
JSON
  touch "$d/calls.log"
  # arm 1 = default (tool search on); arm 2 = ENABLE_TOOL_SEARCH=false (all MCP tools loaded upfront)
  envs=(); [ "$arm" = 2 ] && envs=(ENABLE_TOOL_SEARCH=false)
  prompt=$(cat "$here/tasks/$task.txt")
  if [ "$task" = b ]; then
    prompt+=$'\nEnd your reply with a line starting with "IDs:" followed by the matching IDs as comma-separated integers.'
  fi
  if (cd "$d" && env ${envs[@]+"${envs[@]}"} claude -p "$prompt" --model "$MODEL" \
        --output-format json --strict-mcp-config --mcp-config "$d/mcp.json" --setting-sources project \
        --permission-mode bypassPermissions --max-budget-usd 0.50 > "$d/out.json" 2> "$d/err.txt"); then
    fails=0
  else
    fails=$((fails + 1)); echo "run $task arm$arm rep$rep failed ($fails in a row)" >&2
    [ "$fails" -ge 2 ] && { echo "stopping: repeated errors" >&2; exit 1; }
    continue
  fi
  python3 -I - "$d" "$task" "$arm" "$rep" "$truth" >> "$csv" <<'PY'
import csv, json, re, sys
d, task, arm, rep, truth = sys.argv[1:6]
o = json.load(open(d + "/out.json")); u = o.get("usage", {}); t = json.loads(truth)
calls = [l.split() for l in open(d + "/calls.log") if l.strip()]
res = o.get("result") or ""
if task == "a":
    nums = set(map(int, re.findall(r"\d+", res)))
    ok = set(t["a"]) <= nums and len(t["a"]) in nums
elif task == "b":
    last_line = res.strip().split("\n")[-1].strip()
    ids = re.fullmatch(r"IDs:\s*(\d+(?:\s*,\s*\d+)*)", last_line, re.IGNORECASE)
    ok = ids is not None and set(map(int, ids[1].split(","))) == set(t["b"])
else:
    ok = "pong" in res.lower()
row = [task, arm, rep, u.get("input_tokens"), u.get("cache_read_input_tokens"),
       u.get("cache_creation_input_tokens"), u.get("output_tokens"), o.get("total_cost_usd"), o.get("num_turns"),
       len(calls), sum(int(c[1]) for c in calls), int(ok), int(bool(o.get("is_error")))]
print(",".join(map(str, row)), file=sys.stderr)
csv.writer(sys.stdout).writerow([*row, res])
PY
done; done; done
