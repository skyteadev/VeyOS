#!/usr/bin/env python3
"""Avoid nearby duplicate scheduled/manual matrices on the same commit."""
from datetime import datetime, timezone, timedelta
import json
import os
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parents[2]
out = root / "ci-results/deduplication.json"
out.parent.mkdir(parents=True, exist_ok=True)
event = os.environ.get("GITHUB_EVENT_NAME", "")
sha = os.environ.get("GITHUB_SHA", "")
repo = os.environ.get("GITHUB_REPOSITORY", "")
run_id = os.environ.get("GITHUB_RUN_ID", "")
should_run = True
reason = "push events always test the pushed source commit"
if event in {"workflow_dispatch", "schedule"}:
    response = subprocess.run(["gh", "api", f"repos/{repo}/actions/workflows/full-regression.yml/runs?head_sha={sha}&per_page=100"],
                              check=True, text=True, capture_output=True)
    runs = json.loads(response.stdout).get("workflow_runs", [])
    cutoff = datetime.now(timezone.utc) - timedelta(hours=24)
    recent = []
    for run in runs:
        if str(run.get("id")) == run_id or run.get("head_sha") != sha or run.get("conclusion") != "success":
            continue
        created = datetime.fromisoformat(run["created_at"].replace("Z", "+00:00"))
        if created >= cutoff:
            recent.append(run)
    if recent:
        should_run = False
        reason = "same SHA has a successful full matrix within the 24-hour deduplication window"
    else:
        reason = "no successful full matrix for this SHA in the 24-hour deduplication window"
report = {"event": event, "sha": sha, "should_run_matrix": should_run, "reason": reason,
          "duplicate_run_ids": [row["id"] for row in recent] if event in {"workflow_dispatch", "schedule"} else []}
out.write_text(json.dumps(report, indent=2) + "\n")
print(json.dumps(report))
with open(os.environ["GITHUB_OUTPUT"], "a") as output:
    output.write(f"should_run={str(should_run).lower()}\n")
