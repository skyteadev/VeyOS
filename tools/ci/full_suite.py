#!/usr/bin/env python3
"""Run one existing VeyOS regression entry-point shard and retain its first result."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[2]
RESULT_ROOT = ROOT / "ci-results"


def command(argv: list[str], timeout: int, kind: str = "test", env: dict[str, str] | None = None):
    return {"argv": argv, "timeout_seconds": timeout, "kind": kind, "env": env or {}}


SUITES = {
    "host": [
        command(["make", "m19-host-tests"], 600),
        command(["make", "m19.1-host-tests"], 600),
        command(["make", "uefi-allocation-host-tests"], 120),
        command(["make", "m19.2-a1-full-host-tests"], 600),
        command(["python3", "-m", "unittest", "tools/test_vdfs_check.py", "-v"], 120),
        command(["rustc", "--edition=2021", "--test", "kernel/src/terminal/scrollback.rs", "-o", "/tmp/veyos-ci-scrollback"], 60, "build"),
        command(["/tmp/veyos-ci-scrollback"], 30),
        command(["rustc", "--edition=2021", "--test", "kernel/src/graphics/raster.rs", "-o", "/tmp/veyos-ci-raster"], 60, "build"),
        command(["/tmp/veyos-ci-raster"], 30),
        command(["rustc", "--edition=2021", "--test", "kernel/src/terminal/ansi.rs", "-o", "/tmp/veyos-ci-ansi"], 60, "build"),
        command(["/tmp/veyos-ci-ansi"], 30),
        command(["rustc", "--edition=2021", "--test", "kernel/src/graphics/virtio/protocol.rs", "-o", "/tmp/veyos-ci-gpu-protocol"], 60, "build"),
        command(["timeout", "30", "/tmp/veyos-ci-gpu-protocol"], 40),
    ],
    "m12-m16": [
        command(["make", "m19.2-a1-build"], 1200, "build"),
        command(["python3", "milestone19.2-a1-artifacts/m16-regression/verify-regression.py"], 1200,
                env={"VEYOS_QEMU_ACCEL": "tcg,thread=multi"}),
    ],
    "graphics-xhci": [
        command(["make", "all", "iso", "drivers"], 1200, "build"),
        command(["rustc", "--edition=2021", "--test", "kernel/src/terminal/scrollback.rs", "-o", "/tmp/veyos-ci-scrollback"], 60, "build"),
        command(["/tmp/veyos-ci-scrollback"], 30),
        command(["rustc", "--edition=2021", "--test", "kernel/src/graphics/raster.rs", "-o", "/tmp/veyos-ci-raster"], 60, "build"),
        command(["/tmp/veyos-ci-raster"], 30),
        command(["rustc", "--edition=2021", "--test", "kernel/src/terminal/ansi.rs", "-o", "/tmp/veyos-ci-ansi"], 60, "build"),
        command(["/tmp/veyos-ci-ansi"], 30),
        command(["timeout", "1500", "python3", "graphics-g0.2-artifacts/smoke.py"], 1520),
    ],
    "graphics-gpu": [
        command(["make", "g1-qemu-test"], 2400),
        command(["make", "g31-qemu-test"], 2400),
    ],
    "vdfs-m17": [
        command(["make", "m17-diagnostic-build"], 1800, "build"),
        command(["timeout", "900", "python3", "milestone17-artifacts/persistence-test.py"], 920),
        command(["bash", "milestone17-artifacts/run-host-tests.sh"], 600),
    ],
    "vdfs-m18": [
        command(["make", "m18-diagnostic-build"], 1800, "build"),
        command(["timeout", "1200", "python3", "milestone18-artifacts/persistence-test.py"], 1220),
        command(["bash", "milestone18-artifacts/run-host-tests.sh"], 600),
        command(["timeout", "900", "python3", "milestone18-artifacts/crash-replay-test.py"], 920),
    ],
    "m19-bootstrap": [
        command(["make", "m19-qemu-matrix"], 2400),
    ],
    "m19-kernel-scheduler": [
        command(["make", "m19.1-qemu-test"], 2400),
    ],
    "m19-loader-host": [
        command(["make", "m19.2-a1-build"], 1200, "build"),
        command(["bash", "milestone19.2-a1-artifacts/run-host-tests.sh"], 600),
        command(["timeout", "180", "python3", "milestone19.2-a1-artifacts/loader_rejection_tests.py"], 200),
        command(["timeout", "1200", "python3", "milestone19.2-a1-artifacts/size_matrix.py"], 1220),
    ],
    "m19-loader-bios-smp": [
        command(["make", "m19.2-a1-build"], 1200, "build"),
        command(["timeout", "1200", "python3", "milestone19.2-a1-artifacts/boot_matrix.py"], 1220,
                env={"VEYOS_QEMU_ACCELS": "tcg,thread=multi", "VEYOS_QEMU_CPUS": "1 2 4"}),
        command(["timeout", "1800", "python3", "milestone19.2-a1-artifacts/run_smp_tcg_matrix.py"], 1820),
    ],
    "m19-loader-uefi-gpu": [
        command(["make", "m19.2-a1-build"], 1200, "build"),
        command(["timeout", "1200", "python3", "milestone19.2-a1-artifacts/uefi-loader-fix/boot_matrix.py"], 1220,
                env={"VEYOS_QEMU_ACCELS": "tcg,thread=multi", "VEYOS_QEMU_CPUS": "1 2 4"}),
        command(["timeout", "900", "python3", "milestone19.2-a1-artifacts/g31/smoke-bounded-extended.py"], 920),
    ],
    "m19-kvm-optional": [
        command(["make", "m19.2-a1-build"], 1200, "build"),
        command(["python3", "tools/ci/run_kvm_if_available.py"], 600),
    ],
}


def sha(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def snapshot() -> dict[Path, str]:
    tracked_roots = [ROOT / name for name in (
        "audit-artifacts", "graphics-g0-artifacts", "graphics-g0.1-artifacts", "graphics-g0.2-artifacts",
        "graphics-g1-artifacts", "graphics-g2-artifacts", "graphics-g3-artifacts", "graphics-g3.1-artifacts",
        "milestone12-artifacts", "milestone13-artifacts", "milestone14-artifacts", "milestone15-artifacts",
        "milestone16-artifacts", "milestone17-artifacts", "milestone18-artifacts", "milestone19.0-artifacts",
        "milestone19.1-artifacts", "milestone19.2-artifacts", "milestone19.2-a-artifacts", "milestone19.2-a1-artifacts",
    )]
    state = {}
    for base in tracked_roots:
        if not base.exists():
            continue
        for path in base.rglob("*"):
            if (not path.is_file() or path.suffix.lower() in {".img", ".iso", ".bin", ".elf", ".efi", ".sock"}
                    or "target" in path.parts or "debug" in path.name.lower()):
                continue
            try:
                state[path] = sha(path)
            except OSError:
                pass
    return state


def copy_changed(before: dict[Path, str], destination: Path) -> list[str]:
    changed = []
    for path, old_hash in snapshot().items():
        if before.get(path) == old_hash:
            continue
        # Keep structured reports, serial/QEMU logs, and screenshots, never disk images.
        if path.suffix.lower() not in {".json", ".ppm", ".png"} and path.suffix.lower() != ".log":
            continue
        target = destination / path.relative_to(ROOT)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, target)
        changed.append(str(target.relative_to(ROOT)))
    return changed


def run_one(index: int, spec: dict, suite_dir: Path) -> dict:
    env = os.environ.copy()
    env.update(spec.get("env", {}))
    started_wall = time.time()
    started = time.monotonic()
    log_path = suite_dir / f"{index:02d}-{spec['kind']}.log"
    report_dir = suite_dir / "evidence" / f"step-{index:02d}"
    prior = snapshot()
    status = "FAIL"
    reason = None
    try:
        with log_path.open("wb") as log:
            process = subprocess.Popen(spec["argv"], cwd=ROOT, env=env, stdout=log,
                                       stderr=subprocess.STDOUT, start_new_session=True)
            try:
                code = process.wait(timeout=spec["timeout_seconds"])
                status = "PASS" if code == 0 else "FAIL"
                if code:
                    reason = f"command exited {code}"
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)
                reason = f"timed out after {spec['timeout_seconds']} seconds"
    except Exception as exc:  # record launch errors as actual failures
        reason = f"{type(exc).__name__}: {exc}"
    changed = copy_changed(prior, report_dir)
    with log_path.open("r", errors="replace") as log:
        tail = log.read().splitlines()[-80:]
    print(f"[{status}] {' '.join(spec['argv'])} ({time.monotonic() - started:.1f}s)")
    if reason:
        print(reason)
    for line in tail:
        print(line)
    return {"index": index, "kind": spec["kind"], "command": spec["argv"],
            "status": status, "reason": reason, "started_utc_epoch": started_wall,
            "duration_seconds": round(time.monotonic() - started, 3),
            "timeout_seconds": spec["timeout_seconds"], "log": str(log_path.relative_to(ROOT)),
            "changed_evidence": changed}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("suite", choices=sorted(SUITES))
    args = parser.parse_args()
    run_id = os.environ.get("VEYOS_CI_RUN_KEY") or datetime.now(timezone.utc).strftime("local-%Y%m%dT%H%M%S-%fZ")
    suite_dir = RESULT_ROOT / args.suite / run_id
    suite_dir.mkdir(parents=True)
    started = time.monotonic()
    steps = [run_one(i, spec, suite_dir) for i, spec in enumerate(SUITES[args.suite], 1)]
    counts = {status: sum(step["status"] == status for step in steps) for status in ("PASS", "FAIL", "SKIP")}
    report = {"suite": args.suite, "status": "FAIL" if counts["FAIL"] else "PASS",
              "runner": "ubuntu-24.04", "qemu_baseline": "tcg,thread=multi",
              "duration_seconds": round(time.monotonic() - started, 3), "counts": counts, "steps": steps}
    (suite_dir / "ci-suite.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report["counts"], sort_keys=True))
    return 1 if counts["FAIL"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
