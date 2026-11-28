#!/usr/bin/env bash
# Routing eval: runs the real-provider `eval_*` tests (Sonnet lead, tiny repos) and writes bench/eval/results.md.
# Each test prints one `EVAL {json}` line (task, expected tier, pass, worker turn_end events); temp dirs are gone by then.
# Usage: bench/eval/run.sh   (spends real tokens; roughly cents per task)
#        LEO_NO_PACK=1 bench/eval/run.sh   writes results-nopack.md with default context packs off
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "$here/.eval.XXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$here/../.."

status=0
cargo test -- --ignored --test-threads=1 --nocapture eval_ >"$work/cargo.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
  echo "cargo test exited $status; tail of its log:" >&2
  tail -n 40 "$work/cargo.log" >&2
  exit "$status"
fi
# With --nocapture libtest prefixes the first print with "test name ... ", so cut from "EVAL ".
grep -o 'EVAL {.*' "$work/cargo.log" | sed 's/^EVAL //' >"$work/evals.jsonl" || true

python3 -I - "$work/evals.jsonl" "$work/results.md" <<'PY'
import datetime, json, sys

src, dst = sys.argv[1:3]
order = [
    ("eval_small_rename", "small"),
    ("eval_small_count_todos", "small"),
    ("eval_medium_add_function", "medium"),
    ("eval_medium_fix_stated_cause", "medium"),
    ("eval_large_unknown_off_by_one", "large"),
    ("eval_parallel_isolated_workers", "small"),
]
got = {}
for line in open(src):
    try:
        e = json.loads(line)
        got[e["task"]] = e
    except (ValueError, KeyError):
        pass

rows, passed, routed = [], 0, 0
for name, exp in order:
    e = got.get(name)
    if not e:
        sys.exit(f"missing eval result for {name}")
    runs = e["runs"]
    used = ", ".join(f'{r.get("tier") or "?"}/{r["provider"]}' for r in runs) or "none"
    ok_route = exp in {r.get("tier") for r in runs}
    tin = sum(r.get("tokens_in", 0) for r in runs)
    tout = sum(r.get("tokens_out", 0) for r in runs)
    secs = sum(r.get("duration_ms", 0) for r in runs) / 1000
    passed += e["pass"]
    routed += ok_route
    why = "" if e["pass"] else " " + str(e.get("why") or "").replace("|", "/").replace("\n", " ")[:120]
    rows.append(f"| {name} | {exp} | {used} | {'yes' if ok_route else 'no'} | {tin} / {tout} | {secs:.0f}s | {'pass' if e['pass'] else 'FAIL' + why} |")

out = [
    "# Routing eval",
    "",
    f"Run {datetime.date.today()}. Lead: claude-sonnet-5-5. Tokens and time are worker turns only (the lead is not logged as a run).",
    f"Passed {passed}/{len(order)}; expected tier used in {routed}/{len(order)}.",
    "",
    "| Task | Expected tier | Tiers used (tier/provider) | Expected used | Tokens in / out | Worker time | Result |",
    "|---|---|---|---|---|---|---|",
    *rows,
    "",
]
open(dst, "w").write("\n".join(out))
PY
report="$here/results${LEO_NO_PACK+-nopack}.md"
mv "$work/results.md" "$report"
cat "$report"
