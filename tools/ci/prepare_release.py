#!/usr/bin/env python3
"""Package build outputs and evidence for an immutable VeyOS development release."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import zipfile

ROOT = Path(os.environ.get("VEYOS_ROOT", Path(__file__).resolve().parents[2]))


def run(*args: str) -> str:
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def main() -> None:
    identifier = os.environ["RELEASE_ID"]
    tag = os.environ["RELEASE_TAG"]
    sha = os.environ["SOURCE_SHA"]
    channel = os.environ["RELEASE_CHANNEL"]
    version = os.environ["RELEASE_VERSION"]
    build = os.environ["RELEASE_BUILD"]
    source_run = os.environ["SOURCE_RUN_ID"]
    source_run_url = os.environ["SOURCE_RUN_URL"]
    source_branch = os.environ["SOURCE_BRANCH"]
    if run("git", "rev-parse", "HEAD") != sha:
        raise SystemExit("checked-out source SHA differs from the successful CI commit")
    out = Path(os.environ.get("RELEASE_OUT", ROOT / "release-out"))
    out.mkdir(exist_ok=False)
    assets = {
        f"{identifier}-x86_64-UEFI.iso": Path(os.environ.get("UEFI_ISO", ROOT / "build/veyos.iso")),
        f"{identifier}-x86_64-BIOS.img": Path(os.environ.get("BIOS_IMAGE", ROOT / "build/veyos.img")),
    }
    for name, source in assets.items():
        if not source.is_file() or source.stat().st_size == 0:
            raise SystemExit(f"missing or empty release image: {source}")
        shutil.copy2(source, out / name)

    evidence = Path(os.environ.get("SOURCE_EVIDENCE", ROOT / "source-evidence"))
    candidates = list(evidence.rglob("results.json"))
    result_path = next((path for path in candidates if "aggregate" in path.parts), None)
    if result_path is None:
        raise SystemExit("successful Full Regression aggregate results are missing")
    results = json.loads(result_path.read_text())
    if results.get("status") != "PASS" or results.get("deduplicated"):
        raise SystemExit("source regression report is not a full, passing matrix")
    shutil.copy2(result_path, out / f"{identifier}-ci-results.json")
    acceptance = {
        "schema_version": 1,
        "status": results["status"],
        "source_sha": sha,
        "source_run_id": source_run,
        "source_run_url": source_run_url,
        "counts": results.get("counts", {}),
        "limitations": results.get("limitations", []),
    }
    acceptance_path = out / f"{identifier}-acceptance.json"
    acceptance_path.write_text(json.dumps(acceptance, indent=2) + "\n")
    reports = next(iter(evidence.rglob("test-reports.zip")), None)
    report_asset = f"{identifier}-test-reports.zip"
    if reports is not None:
        shutil.copy2(reports, out / report_asset)
    else:
        # The aggregate job archives actual per-suite JSON and logs. A missing
        # archive is an error: release evidence must not be silently omitted.
        raise SystemExit("Full Regression test report archive is missing")

    metadata = {
        "schema_version": 1,
        "release": identifier,
        "tag": tag,
        "channel": channel,
        "version": version,
        "build": build,
        "license": "AGPL-3.0-only",
        "source": {"repository": os.environ["GITHUB_REPOSITORY"], "branch": source_branch,
                   "commit": sha, "full_regression_run": source_run,
                   "full_regression_attempt": os.environ["SOURCE_RUN_ATTEMPT"],
                   "full_regression_url": source_run_url},
        "release_workflow_run": {"id": os.environ["GITHUB_RUN_ID"],
                                  "attempt": os.environ.get("GITHUB_RUN_ATTEMPT", "1"),
                                  "url": f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']}"},
        "required_ci_runs": {
            "fast_ci": {"id": os.environ["FAST_RUN_ID"],
                        "url": f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['FAST_RUN_ID']}"},
            "security": {"id": os.environ["SECURITY_RUN_ID"],
                         "url": f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['SECURITY_RUN_ID']}"},
        },
        "acceptance": acceptance,
        "limitations": ["QEMU evidence does not verify HP 240 G8 or VMware bare-metal support.",
                        "The BIOS image is a custom boot image, not a physical disk installer."],
    }
    (out / f"{identifier}-metadata.json").write_text(json.dumps(metadata, indent=2) + "\n")

    old_tags = run("git", "tag", "--list", f"v*-{channel.lower()}.*", "--sort=-version:refname").splitlines()
    previous = next((item for item in old_tags if item != tag), None)
    revision = f"{previous}..{sha}" if previous else sha
    lines = run("git", "log", "--reverse", "--format=%H%x09%s", revision).splitlines()
    sections: dict[str, list[str]] = {"Added": [], "Changed": [], "Fixed": [], "Security": [], "Other": []}
    categories = {"feat": "Added", "add": "Added", "change": "Changed", "refactor": "Changed",
                  "fix": "Fixed", "bugfix": "Fixed", "security": "Security"}
    for line in lines:
        commit, subject = line.split("\t", 1)
        prefix = re.match(r"([A-Za-z]+)(?:\([^)]*\))?!?:\s*(.*)", subject)
        category = categories.get(prefix.group(1).lower(), "Other") if prefix else "Other"
        summary = prefix.group(2) if prefix else subject
        sections[category].append(f"- {summary} ([{commit[:10]}](https://github.com/{os.environ['GITHUB_REPOSITORY']}/commit/{commit}))")
    notes = [f"# {identifier}", "", f"**Tag:** `{tag}`  ", f"**Source:** `{sha}` on `{source_branch}`  ",
             f"**Full Regression:** [run {source_run}]({source_run_url})  ",
             f"**Fast CI:** [run {os.environ['FAST_RUN_ID']}](https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['FAST_RUN_ID']})  ",
             f"**Security:** [run {os.environ['SECURITY_RUN_ID']}](https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['SECURITY_RUN_ID']})  ",
             f"**Release workflow:** https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']}", ""]
    for title, entries in sections.items():
        if entries:
            notes.extend([f"## {title}", "", *entries, ""])
    counts = results.get("counts", {})
    notes.extend(["## Verified results", "",
                  "Counts are reported separately by full-matrix command outcomes and test reports; they are not combined into a misleading single denominator.", "",
                  f"- Commands/build steps: `{json.dumps(counts.get('commands_including_build_steps', {}), sort_keys=True)}`",
                  f"- Reported QEMU/host cases: `{json.dumps(counts.get('reported_qemu_or_host_cases', {}), sort_keys=True)}`",
                  f"- NOT VERIFIED limitations: `{counts.get('NOT VERIFIED', 0)}`", "",
                  "## Hardware validation limitations", "",
                  "QEMU results do not establish bare-metal HP 240 G8, VMware, or USB-only HID reliability. See the attached acceptance and test-report files.", ""])
    notes_path = out / f"{identifier}-release-notes.md"
    notes_path.write_text("\n".join(notes))
    with zipfile.ZipFile(out / report_asset, "a", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.write(acceptance_path, acceptance_path.name)
        archive.write(notes_path, notes_path.name)

    manifest_path = out / f"{identifier}-manifest.json"
    sums_path = out / f"{identifier}-SHA256SUMS.txt"
    # Include every uploaded asset in the manifest. The checksum file cannot
    # checksum itself, but it and the manifest are still verified as assets.
    manifest_files = sorted(
        [path.name for path in out.iterdir() if path.is_file()]
        + [manifest_path.name, sums_path.name]
    )
    manifest_path.write_text(json.dumps({"identifier": identifier, "tag": tag,
        "source_sha": sha, "files": manifest_files}, indent=2) + "\n")
    sums = []
    for path in sorted(out.iterdir()):
        if path.is_file() and path.name != f"{identifier}-SHA256SUMS.txt":
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            sums.append(f"{digest}  {path.name}")
    sums_path.write_text("\n".join(sums) + "\n")
    print(json.dumps({"identifier": identifier, "tag": tag, "source_sha": sha,
                      "assets": sorted(path.name for path in out.iterdir() if path.is_file())}, indent=2))


if __name__ == "__main__":
    main()
