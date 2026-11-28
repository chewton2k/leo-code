#!/usr/bin/env python3
"""Fake stdio MCP server for the leo Code Mode benchmark. Stdlib only, no network.
Set FAKE_MCP_LOG=<file> to append one line per tools/call: "<tool> <result bytes>"."""
import json, os, random, sys

AREAS = ["auth", "billing", "search", "upload", "export", "sync", "editor", "api"]
SYMPTOMS = ["crashes on startup", "returns a timeout under load", "shows stale data", "leaks memory",
            "fails with a 500", "is slow on large inputs", "drops the connection", "renders wrong colors",
            "request timeout after 30s", "ignores the retry setting"]
PRIORITIES = ["low", "medium", "high"]

def make_issues():
    r = random.Random(7)
    out = []
    for i in range(1, 201):
        area, sym = r.choice(AREAS), r.choice(SYMPTOMS)
        out.append({
            "id": i, "title": f"{area} {sym}",
            "status": r.choice(["open", "open", "closed"]),
            "priority": r.choice(PRIORITIES),
            "assignee": r.choice(["ana", "bo", "cy", None]),
            "labels": r.sample(["bug", "perf", "ux", "infra", "docs"], 2),
            "body": f"Seen in {area} when the service {sym}. Build {r.randint(1000, 9999)}.",
        })
    return out

ISSUES = make_issues()

TOOLS = [
    {"name": "search_issues", "description": "Search issues by text; returns up to 200 full records.",
     "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}},
    {"name": "get_issue", "description": "Get one issue record by numeric id.",
     "inputSchema": {"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]}},
    {"name": "ping", "description": "Returns pong.", "inputSchema": {"type": "object", "properties": {}}},
]

def call(name, a):
    if name == "search_issues":
        return json.dumps(ISSUES)  # the query is ignored on purpose: the result is always the big one
    if name == "get_issue":
        i = a.get("id")
        return json.dumps(next((x for x in ISSUES if x["id"] == i), {"error": "not found"}))
    if name == "ping":
        return "pong"
    raise KeyError(name)

def handle(m):
    meth, a = m.get("method"), m.get("params") or {}
    if meth == "initialize":
        return {"protocolVersion": a.get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake", "version": "1"}}
    if meth == "tools/list":
        return {"tools": TOOLS}
    if meth == "tools/call":
        try:
            text = call(a.get("name"), a.get("arguments") or {})
        except KeyError:
            return {"content": [{"type": "text", "text": "unknown tool"}], "isError": True}
        if os.environ.get("FAKE_MCP_LOG"):
            with open(os.environ["FAKE_MCP_LOG"], "a") as f:
                f.write(f"{a['name']} {len(text.encode())}\n")
        return {"content": [{"type": "text", "text": text}]}
    if meth == "ping":
        return {}
    raise LookupError(meth)

for line in sys.stdin:
    if not line.strip():
        continue
    m = json.loads(line)
    if "id" not in m:  # notification
        continue
    try:
        res = {"jsonrpc": "2.0", "id": m["id"], "result": handle(m)}
    except LookupError:
        res = {"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "method not found"}}
    print(json.dumps(res), flush=True)
