#!/usr/bin/env python3
"""Aggregate actual suite command outcomes and preserve per-test JSON evidence."""
import argparse
from pathlib import Path
import json
import zipfile

ROOT = Path(__file__).resolve().parents[2]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--deduplicated", action="store_true")
    parser.add_argument("--upstream-failed", action="store_true")
    args = parser.parse_args()
    suite_reports = sorted(args.evidence.rglob("ci-suite.json"))
    commands = []
    suite_status = {"PASS": 0, "FAIL": 0, "SKIP": 0}
    for path in suite_reports:
        report = json.loads(path.read_text())
        report["artifact_report"] = str(path.relative_to(args.evidence))
        suite_status[report["status"]] = suite_status.get(report["status"], 0) + 1
        for step in report.get("steps", []):
            item = {"suite": report["suite"], **step}
            commands.append(item)
    command_counts = {"PASS": 0, "FAIL": 0, "SKIP": 0}
    for item in commands:
        command_counts[item["status"]] = command_counts.get(item["status"], 0) + 1
    coverage = json.loads((ROOT / "tools/ci/coverage-limitations.json").read_text())
    coverage_counts = {"NOT VERIFIED": sum(row["status"] == "NOT VERIFIED" for row in coverage["tests"])}
    case_counts = {"PASS": 0, "FAIL": 0, "SKIP": 0}
    case_sources = []
    failed_reports = []
    for path in sorted(args.evidence.rglob("*.json")):
        if path.name in {"ci-suite.json", "ci-results.json"}:
            continue
        try:
            data = json.loads(path.read_text())
        except (OSError, UnicodeError, json.JSONDecodeError):
            continue
        if isinstance(data, dict) and str(data.get("status", "")).upper() == "FAIL":
            failed_reports.append(str(path.relative_to(args.evidence)))
        items = data if isinstance(data, list) else data.get("cases", data.get("results", [])) if isinstance(data, dict) else []
        if not isinstance(items, list):
            continue
        observed = {"PASS": 0, "FAIL": 0, "SKIP": 0}
        for row in items:
            if not isinstance(row, dict):
                continue
            status = str(row.get("status", "")).upper()
            if status in observed:
                observed[status] += 1
        if sum(observed.values()):
            for status, count in observed.items():
                case_counts[status] += count
            case_sources.append({"report": str(path.relative_to(args.evidence)), "counts": observed})
    # Treat structured test failures as failures even if a legacy harness exits
    # zero. Otherwise the release gate could publish a PASS while its evidence
    # archive explicitly contains failed cases.
    failed = (args.upstream_failed or command_counts["FAIL"] > 0
              or suite_status["FAIL"] > 0 or case_counts["FAIL"] > 0
              or bool(failed_reports))
    summary = {
        "schema_version": 1,
        "workflow": "Full Regression",
        "status": "FAIL" if failed else "PASS",
        "deduplicated": args.deduplicated,
        "counts": {
            "suite_jobs": suite_status,
            "commands_including_build_steps": command_counts,
            "build_commands": {k: sum(item["status"] == k and item["kind"] == "build" for item in commands) for k in command_counts},
            "test_commands": {k: sum(item["status"] == k and item["kind"] == "test" for item in commands) for k in command_counts},
            "reported_qemu_or_host_cases": case_counts,
            **coverage_counts,
        },
        "suite_reports": [json.loads(path.read_text()) for path in suite_reports],
        "case_report_sources": case_sources,
        "failed_structured_reports": failed_reports,
        "limitations": coverage["tests"],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(summary, indent=2) + "\n")
    if args.deduplicated:
        print("full matrix deduplicated; no regression commands were reclassified")
        return 1 if failed else 0
    with zipfile.ZipFile(args.output.parent / "test-reports.zip", "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(args.evidence.rglob("*")):
            if path.is_file() and path.suffix.lower() in {".json", ".log", ".txt"}:
                archive.write(path, path.relative_to(args.evidence))
    print(json.dumps(summary["counts"], indent=2))
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
