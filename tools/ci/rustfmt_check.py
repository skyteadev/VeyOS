#!/usr/bin/env python3
"""Gate formatting of changed Rust files and retain the known whole-tree baseline."""
from __future__ import annotations
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "ci-results" / "rustfmt"

def run(args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

def main() -> int:
    base = os.environ.get("BASE_SHA", "")
    head = os.environ.get("HEAD_SHA", "")
    if not head:
        head = run(["git", "rev-parse", "HEAD"]).stdout.strip()
    if not base or set(base) == {"0"}:
        parent = run(["git", "rev-parse", f"{head}^"])
        if parent.returncode:
            raise SystemExit("cannot determine a base commit for changed-file formatting")
        base = parent.stdout.strip()
    changed = run(["git", "diff", "--name-only", base, head, "--", "*.rs"])
    if changed.returncode:
        raise SystemExit(changed.stdout)
    rust_files = [name for name in changed.stdout.splitlines()
                  if (ROOT / name).is_file() and (ROOT / name).suffix == ".rs"]
    file_results = []
    for name in rust_files:
        result = run(["rustfmt", "+nightly", "--edition", "2021", "--check", name])
        file_results.append({"path": name, "status": "PASS" if result.returncode == 0 else "FAIL",
                             "output": result.stdout[-4000:]})
    whole_tree = []
    for manifest in ("kernel/Cargo.toml", "uefi_loader/Cargo.toml"):
        result = run(["cargo", "+nightly", "fmt", "--manifest-path", manifest, "--all", "--", "--check"])
        whole_tree.append({"manifest": manifest, "status": "PASS" if result.returncode == 0 else "FAIL",
                           "exit_code": result.returncode, "log": result.stdout})
    OUT.mkdir(parents=True, exist_ok=True)
    report = {
        "changed_files": {"status": "FAIL" if any(x["status"] == "FAIL" for x in file_results) else "PASS",
                          "base_sha": base, "head_sha": head, "files_checked": file_results},
        "whole_repository_baseline": {
            "status": "FAIL" if any(x["status"] == "FAIL" for x in whole_tree) else "PASS",
            "known_historical_failure": True,
            "reason": "Repository-wide cargo fmt --check is an existing formatting debt; CI reports it without mass-formatting unrelated kernel files.",
            "checks": whole_tree,
        },
    }
    (OUT / "rustfmt.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"Changed Rust files: {report['changed_files']['status']} ({len(rust_files)} files)")
    if report["whole_repository_baseline"]["status"] == "FAIL":
        print("::warning::Repository-wide formatting baseline still fails; see rustfmt artifact. This is isolated from changed-file enforcement.")
    else:
        print("Repository-wide formatting baseline: PASS")
    return 1 if report["changed_files"]["status"] == "FAIL" else 0

if __name__ == "__main__":
    raise SystemExit(main())
