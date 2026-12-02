import json
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("aggregate_full_results.py")


class FullResultAggregationTests(unittest.TestCase):
    def test_case_failure_fails_aggregate_even_when_harness_exit_was_success(self):
        with tempfile.TemporaryDirectory(prefix="veyos-aggregate-test-") as temporary:
            root = Path(temporary)
            evidence = root / "evidence"
            evidence.mkdir()
            (evidence / "ci-suite.json").write_text(json.dumps({
                "suite": "fixture", "status": "PASS", "counts": {"PASS": 1, "FAIL": 0, "SKIP": 0},
                "steps": [{"kind": "test", "status": "PASS", "command": ["fixture"]}],
            }))
            (evidence / "legacy-results.json").write_text(json.dumps({
                "cases": [{"name": "case-that-failed", "status": "FAIL"}],
            }))
            (evidence / "second-suite").mkdir()
            (evidence / "second-suite" / "ci-suite.json").write_text(json.dumps({
                "suite": "second", "status": "PASS", "counts": {"PASS": 1, "FAIL": 0, "SKIP": 0},
                "steps": [{"kind": "test", "status": "PASS", "command": ["fixture-two"]}],
            }))
            output = root / "out" / "results.json"
            result = subprocess.run([
                "python3", str(SCRIPT), "--evidence", str(evidence), "--output", str(output),
            ], capture_output=True, text=True)
            report = json.loads(output.read_text())
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertEqual(report["status"], "FAIL")
            self.assertEqual(report["counts"]["suite_jobs"]["PASS"], 2)
            self.assertEqual(report["counts"]["reported_qemu_or_host_cases"]["FAIL"], 1)


if __name__ == "__main__":
    unittest.main()
