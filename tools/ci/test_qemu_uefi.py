import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from qemu_uefi import firmware_args


class QemuUefiArgumentTests(unittest.TestCase):
    def test_split_firmware_uses_readonly_code_and_private_vars_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            code = root / "OVMF_CODE.fd"
            template = root / "OVMF_VARS.fd"
            code.write_bytes(b"code")
            template.write_bytes(b"vars-template")
            with patch.dict(os.environ, {"OVMF_CODE": str(code), "OVMF_VARS": str(template)}, clear=False):
                first = firmware_args("first test")
                second = firmware_args("second")
            self.assertEqual(first[0:2], ["-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}"])
            self.assertEqual(second[0:2], first[0:2])
            first_vars = first[3].split("file=", 1)[1]
            second_vars = second[3].split("file=", 1)[1]
            self.assertNotEqual(first_vars, second_vars)
            self.assertEqual(Path(first_vars).read_bytes(), b"vars-template")
            self.assertEqual(Path(second_vars).read_bytes(), b"vars-template")

    def test_combined_firmware_uses_bios_mode(self):
        with tempfile.TemporaryDirectory() as directory:
            firmware = Path(directory) / "OVMF.fd"
            firmware.write_bytes(b"combined")
            with patch.dict(os.environ, {"OVMF": str(firmware)}, clear=True):
                self.assertEqual(firmware_args("combined"), ["-bios", str(firmware)])


if __name__ == "__main__":
    unittest.main()
