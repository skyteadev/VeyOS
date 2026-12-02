import tempfile
from pathlib import Path
import unittest

from disposable_token import TOKEN, ensure


class DisposableTokenTests(unittest.TestCase):
    def test_creates_private_token_and_reuses_exact_contents(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "diagnostics" / "disposable-token"
            ensure(path)
            ensure(path)
            self.assertEqual(path.read_bytes(), TOKEN)

    def test_refuses_to_overwrite_unexpected_existing_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "disposable-token"
            path.write_bytes(b"keep existing bytes")
            with self.assertRaises(SystemExit):
                ensure(path)
            self.assertEqual(path.read_bytes(), b"keep existing bytes")


if __name__ == "__main__":
    unittest.main()
