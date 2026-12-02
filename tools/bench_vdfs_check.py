#!/usr/bin/env python3
"""Repeatable read-only VDFS checker timing; writes results only to a new JSON file."""
import argparse
import hashlib
import importlib.util
import json
import pathlib
import platform
import statistics
import time

parser = argparse.ArgumentParser()
parser.add_argument("image", type=pathlib.Path)
parser.add_argument("output", type=pathlib.Path)
parser.add_argument("--samples", type=int, default=5)
args = parser.parse_args()
if args.samples < 3 or args.samples > 100:
    raise SystemExit("samples must be between 3 and 100")
spec = importlib.util.spec_from_file_location("vdfs_check", "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
raw = args.image.read_bytes()
digest = hashlib.sha256(raw).hexdigest()
samples_ms = []
for _ in range(args.samples):
    start = time.perf_counter_ns()
    report = checker.check_image(raw)
    samples_ms.append((time.perf_counter_ns() - start) / 1_000_000)
    if report["status"] != "clean":
        raise SystemExit(f"checker rejected image: {report['errors']}")
result = {
    "benchmark": "read-only VDFS checker full validation",
    "status": "PASS",
    "clock": "time.perf_counter_ns (monotonic high-resolution host clock)",
    "environment": {"platform": platform.platform(), "python": platform.python_version()},
    "image_bytes": len(raw),
    "image_sha256": digest,
    "sample_count": len(samples_ms),
    "samples_ms": samples_ms,
    "mean_ms": statistics.mean(samples_ms),
    "min_ms": min(samples_ms),
    "max_ms": max(samples_ms),
    "status_checked_each_sample": "clean",
}
with args.output.open("x") as out:
    json.dump(result, out, indent=2)
    out.write("\n")
print(json.dumps(result, indent=2))
