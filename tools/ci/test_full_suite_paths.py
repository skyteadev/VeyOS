import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import full_suite


class SuiteArtifactPathTests(unittest.TestCase):
    def test_attempt_key_controls_output_path_without_overriding_github_reserved_vars(self):
        with tempfile.TemporaryDirectory(prefix="veyos-ci-path-test-") as temporary:
            report_root = Path(temporary) / "ci-results"
            original_suite = full_suite.SUITES["host"]
            original_root = full_suite.RESULT_ROOT
            original_argv = sys.argv
            try:
                full_suite.SUITES["host"] = []
                full_suite.RESULT_ROOT = report_root
                sys.argv = ["full_suite.py", "host"]
                with patch.dict(os.environ, {
                    "GITHUB_RUN_ID": "reserved-run-id",
                    "VEYOS_CI_RUN_KEY": "run-99-attempt-2",
                }, clear=False):
                    self.assertEqual(full_suite.main(), 0)
                path = report_root / "host" / "run-99-attempt-2" / "ci-suite.json"
                report = json.loads(path.read_text())
                self.assertEqual(report["status"], "PASS")
            finally:
                full_suite.SUITES["host"] = original_suite
                full_suite.RESULT_ROOT = original_root
                sys.argv = original_argv


if __name__ == "__main__":
    unittest.main()
