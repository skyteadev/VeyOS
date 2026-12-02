#!/usr/bin/env python3
"""Verify that a release is based on successful, trusted CI for one main commit."""
from __future__ import annotations

import json
import os
import re
import subprocess
import time
from pathlib import Path

from release_names import build_number, identifiers


def api(path: str) -> dict:
    return json.loads(subprocess.check_output(["gh", "api", path], text=True))


def workflow_file(run: dict) -> str:
    return str(run.get("path", "")).split("@", 1)[0]


def output(key: str, value: str) -> None:
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
        stream.write(f"{key}={value}\n")


def main() -> int:
    repo = os.environ["GITHUB_REPOSITORY"]
    event_name = os.environ["GITHUB_EVENT_NAME"]
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    if event_name == "workflow_run":
        if event.get("action") != "completed":
            raise SystemExit("release workflow must follow a completed workflow_run")
        source_id = str(event["workflow_run"]["id"])
        channel = "Dev"
        requested_version = ""
    elif event_name == "workflow_dispatch":
        source_id = str(event.get("inputs", {}).get("source_run_id", ""))
        channel = str(event.get("inputs", {}).get("channel", "Dev"))
        requested_version = str(event.get("inputs", {}).get("version", ""))
    else:
        raise SystemExit(f"unsupported release trigger: {event_name}")

    if not source_id.isdecimal():
        raise SystemExit("a valid full-regression source run ID is required")
    if channel not in {"Dev", "Nightly", "Alpha", "Beta", "RC"}:
        raise SystemExit("development release workflow does not publish Stable")
    source = api(f"repos/{repo}/actions/runs/{source_id}")
    if source.get("repository", {}).get("full_name", "").lower() != repo.lower():
        raise SystemExit("source workflow run is not from this repository")
    if (workflow_file(source) != ".github/workflows/full-regression.yml"
            or source.get("event") != "push"
            or source.get("head_branch") != "main"
            or source.get("status") != "completed"
            or source.get("conclusion") != "success"):
        raise SystemExit("source must be a successful Full Regression push run for main")
    sha = source.get("head_sha", "")
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise SystemExit("source run has an invalid commit SHA")

    # A full-matrix PASS alone is not the complete release gate. Wait briefly
    # for the concurrent Fast CI and Security workflows on the same source SHA.
    required = {"Fast CI": ".github/workflows/fast-ci.yml", "Security": ".github/workflows/security.yml"}
    deadline = time.monotonic() + 30 * 60
    checked: dict[str, dict] = {}
    while time.monotonic() < deadline:
        runs = api(f"repos/{repo}/actions/runs?head_sha={sha}&per_page=100").get("workflow_runs", [])
        pending = False
        for label, path in required.items():
            candidates = [run for run in runs if workflow_file(run) == path and run.get("head_sha") == sha
                         and run.get("event") == "push" and run.get("head_branch") == "main"]
            if not candidates:
                pending = True
                continue
            latest = max(candidates, key=lambda row: (row.get("run_number", 0), row.get("run_attempt", 1)))
            if latest.get("status") != "completed":
                pending = True
                continue
            if latest.get("conclusion") != "success":
                raise SystemExit(f"required {label} run concluded {latest.get('conclusion')}")
            checked[label] = latest
        if not pending and len(checked) == len(required):
            break
        time.sleep(30)
    else:
        raise SystemExit("timed out waiting for required Fast CI and Security results")

    if requested_version:
        version = requested_version
    else:
        manifest = subprocess.check_output(["git", "show", f"{sha}:kernel/Cargo.toml"], text=True)
        match = re.search(r'(?m)^version\s*=\s*"([^"]+)"\s*$', manifest)
        if not match:
            raise SystemExit("kernel Cargo.toml has no release version")
        version = match.group(1)
    build = build_number(int(os.environ["GITHUB_RUN_NUMBER"]),
                         int(os.environ.get("GITHUB_RUN_ATTEMPT", "1")))
    try:
        identifier, tag = identifiers(version, channel, build)
    except ValueError as exc:
        raise SystemExit(str(exc)) from exc
    existing = subprocess.run(["gh", "api", f"repos/{repo}/git/ref/tags/{tag}"],
                              capture_output=True, text=True)
    if existing.returncode == 0:
        raise SystemExit(f"refusing to reuse existing tag {tag}")
    if "HTTP 404" not in existing.stderr:
        raise SystemExit(f"GitHub tag lookup failed unexpectedly: {existing.stderr.strip()}")

    output("source_sha", sha)
    output("source_run_id", source_id)
    output("source_run_attempt", str(source.get("run_attempt", 1)))
    output("source_run_url", source["html_url"])
    output("source_branch", source["head_branch"])
    output("channel", channel)
    output("version", version)
    output("build", f"{build:04d}")
    output("identifier", identifier)
    output("tag", tag)
    output("fast_run_id", str(checked["Fast CI"]["id"]))
    output("security_run_id", str(checked["Security"]["id"]))
    print(json.dumps({"identifier": identifier, "tag": tag, "source_sha": sha,
                      "source_run": source_id, "source_run_attempt": source.get("run_attempt", 1),
                      "required_runs": {k: v["id"] for k, v in checked.items()}}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
