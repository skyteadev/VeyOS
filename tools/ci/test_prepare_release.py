import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
import zipfile


SCRIPT = Path(__file__).with_name("prepare_release.py")


class ReleasePackageTests(unittest.TestCase):
    def test_versioned_package_contains_verified_inputs_and_sums(self):
        with tempfile.TemporaryDirectory(prefix="veyos-release-package-test-") as temporary:
            root = Path(temporary)
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            subprocess.run(["git", "-C", str(root), "config", "user.name", "CI test"], check=True)
            subprocess.run(["git", "-C", str(root), "config", "user.email", "ci@example.invalid"], check=True)
            source = root / "source.txt"
            source.write_text("test source revision\n")
            subprocess.run(["git", "-C", str(root), "add", "source.txt"], check=True)
            subprocess.run(["git", "-C", str(root), "commit", "-qm", "feat: package test"], check=True)
            sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()

            evidence = root / "source-evidence" / "aggregate"
            evidence.mkdir(parents=True)
            (evidence / "results.json").write_text(json.dumps({
                "status": "PASS", "deduplicated": False,
                "counts": {"commands_including_build_steps": {"PASS": 2, "FAIL": 0, "SKIP": 1},
                           "reported_qemu_or_host_cases": {"PASS": 1, "FAIL": 0, "SKIP": 0},
                           "NOT VERIFIED": 2},
                "limitations": [{"status": "NOT VERIFIED", "name": "bare metal"}],
            }))
            with zipfile.ZipFile(evidence / "test-reports.zip", "w") as archive:
                archive.writestr("suite/ci-suite.json", "{\"status\":\"PASS\"}\n")

            iso = root / "input.iso"
            bios = root / "input.img"
            iso.write_bytes(b"fixture only: not bootable\n")
            bios.write_bytes(b"fixture only: not bootable\n")
            identifier = "VeyOS-0.1.0-Dev-0001"
            output = root / "packaged-release"
            env = os.environ | {
                "VEYOS_ROOT": str(root), "RELEASE_OUT": str(output),
                "SOURCE_EVIDENCE": str(root / "source-evidence"),
                "UEFI_ISO": str(iso), "BIOS_IMAGE": str(bios),
                "RELEASE_ID": identifier, "RELEASE_TAG": "v0.1.0-dev.0001",
                "RELEASE_CHANNEL": "Dev", "RELEASE_VERSION": "0.1.0", "RELEASE_BUILD": "0001",
                "SOURCE_SHA": sha, "SOURCE_RUN_ID": "101", "SOURCE_RUN_ATTEMPT": "2",
                "SOURCE_RUN_URL": "https://github.com/skyteadev/VeyOS/actions/runs/101",
                "SOURCE_BRANCH": "main", "FAST_RUN_ID": "102", "SECURITY_RUN_ID": "103",
                "GITHUB_REPOSITORY": "skyteadev/VeyOS", "GITHUB_RUN_ID": "104",
                "GITHUB_RUN_ATTEMPT": "1",
            }
            subprocess.run(["python3", str(SCRIPT)], cwd=root, env=env, check=True,
                           stdout=subprocess.PIPE, text=True)

            expected_images = {
                f"{identifier}-x86_64-UEFI.iso": iso.read_bytes(),
                f"{identifier}-x86_64-BIOS.img": bios.read_bytes(),
            }
            for name, content in expected_images.items():
                self.assertEqual((output / name).read_bytes(), content)
            manifest = json.loads(next(output.glob("*-manifest.json")).read_text())
            self.assertEqual(manifest["tag"], "v0.1.0-dev.0001")
            self.assertEqual(manifest["source_sha"], sha)
            self.assertEqual(set(manifest["files"]), {p.name for p in output.iterdir()})
            self.assertTrue(any(name == f"{identifier}-x86_64-UEFI.iso" for name in manifest["files"]))
            self.assertFalse(any(name.startswith(f"VeyOS-{identifier}") for name in manifest["files"]))
            metadata = json.loads(next(output.glob("*-metadata.json")).read_text())
            self.assertEqual(metadata["license"], "AGPL-3.0-only")
            self.assertEqual(metadata["source"]["full_regression_attempt"], "2")
            self.assertEqual(metadata["acceptance"]["status"], "PASS")
            sums = next(output.glob("*-SHA256SUMS.txt")).read_text().splitlines()
            for line in sums:
                digest, name = line.split("  ", 1)
                self.assertEqual(digest, hashlib.sha256((output / name).read_bytes()).hexdigest())
            with zipfile.ZipFile(next(output.glob("*-test-reports.zip"))) as archive:
                self.assertTrue(any(name.endswith("-acceptance.json") for name in archive.namelist()))
                self.assertTrue(any(name.endswith("-release-notes.md") for name in archive.namelist()))


if __name__ == "__main__":
    unittest.main()
