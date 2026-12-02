#!/usr/bin/env python3
"""Write a machine-readable PASS/FAIL/SKIP summary from actual Actions step outcomes."""
import json
import os
from pathlib import Path


def main() -> None:
    workflow = os.environ["SUMMARY_NAME"]
    status_map = json.loads(os.environ["STEP_OUTCOMES"])
    rows = []
    for name, outcome in status_map.items():
        status = {"success": "PASS", "failure": "FAIL", "cancelled": "FAIL", "skipped": "SKIP"}.get(outcome, "SKIP")
        rows.append({"name": name, "status": status,
                     "reason": None if status != "SKIP" else "step was not reached or was not applicable"})
    counts = {key: sum(row["status"] == key for row in rows) for key in ("PASS", "FAIL", "SKIP")}
    overall = "FAIL" if counts["FAIL"] else "PASS"
    report = {
        "schema_version": 1,
        "workflow": workflow,
        "status": overall,
        "commit": os.environ.get("GITHUB_SHA"),
        "branch": os.environ.get("GITHUB_REF_NAME"),
        "run_id": os.environ.get("GITHUB_RUN_ID"),
        "run_attempt": os.environ.get("GITHUB_RUN_ATTEMPT"),
        "run_url": f"https://github.com/{os.environ.get('GITHUB_REPOSITORY')}/actions/runs/{os.environ.get('GITHUB_RUN_ID')}",
        "runner": "ubuntu-24.04",
        "counts": counts,
        "steps": rows,
    }
    out = Path(os.environ["SUMMARY_PATH"])
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(report, indent=2) + "\n")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(f"## {workflow}: {overall}\n\n")
        summary.write("| Status | Count |\n|---|---:|\n")
        for key, value in counts.items():
            summary.write(f"| {key} | {value} |\n")
        summary.write("\nSee the uploaded JSON report for individual step outcomes.\n")


if __name__ == "__main__":
    main()
