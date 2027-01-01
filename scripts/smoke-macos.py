"""Exercise the packaged app with a saved archive and no live providers."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def main():
    executable = Path(sys.argv[1]).resolve() / "Contents/MacOS/leo-code"
    if "MIT License" not in (executable.parents[1] / "Resources/pele-LICENSE").read_text():
        raise SystemExit("The app is missing the pele license")
    with tempfile.TemporaryDirectory(prefix="leo-macos-smoke-") as scratch:
        root = Path(scratch)
        data = root / "data"
        data.mkdir()
        projects = [
            {"id": "main", "name": "Main project", "path": scratch},
            {"id": "other", "name": "Other project", "path": scratch},
        ]
        base = {"provider": "codex", "model": "default", "status": "Idle"}
        threads = [
            dict(base, id="failed", project="other", title="Repair failing tests", status="Failed", turn=1),
            dict(base, id="lead", project="main", title="Review the release"),
            dict(base, id="archived", project="main", parent="lead", title="Previous build",
                 archived=True, turn=1, last_active=1, final_text="Build checked"),
        ]
        (data / "state.json.bak").write_text(json.dumps({"projects": projects, "threads": threads}))
        steps = root / "steps.txt"
        steps.write_text(
            "expect-threads 3\n"
            "expect-status idle\n"
            "click agents\n"
            "click agent-first\n"
            "expect-status failed\n"
            "quit\n"
        )
        env = os.environ | {
            "LEO_DATA_DIR": str(data),
            "LEO_NO_UPDATE": "1",
            "LEO_REPORT_DIR": scratch,
            "LEO_SCRIPT": str(steps),
            "LEO_SIZE": "1000x660",
            "LEO_T0": str(time.time_ns()),
        }
        log_path = root / "app.log"
        with log_path.open("wb") as log:
            try:
                result = subprocess.run([executable], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=35)
            finally:
                print(log_path.read_text(errors="replace"), end="")
        if result.returncode:
            raise SystemExit(f"Leo Code exited with status {result.returncode}")
        if "first frame" not in log_path.read_text(errors="replace"):
            raise SystemExit("Leo Code did not paint its first frame")
        report = (root / "report.md").read_text()
        if "6 steps, 0 failed" not in report:
            raise SystemExit(report)
        restored = json.loads((data / "state.json").read_text())
        if not any(t["id"] == "archived" and t["archived"] for t in restored["threads"]):
            raise SystemExit("Archived worker was not preserved")


if __name__ == "__main__":
    main()
