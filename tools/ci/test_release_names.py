import unittest

from release_names import build_number, identifiers


class ReleaseIdentifierTests(unittest.TestCase):
    def test_dev_release_matches_public_format(self):
        self.assertEqual(
            identifiers("0.0.1", "Dev", 1),
            ("VeyOS-0.0.1-Dev-0001", "v0.0.1-dev.0001"),
        )

    def test_build_width_is_minimum_four_digits(self):
        self.assertEqual(identifiers("1.2.3", "RC", 12345),
                         ("VeyOS-1.2.3-RC-12345", "v1.2.3-rc.12345"))

    def test_all_documented_channels_format(self):
        for channel in ("Dev", "Nightly", "Alpha", "Beta", "RC", "Stable"):
            with self.subTest(channel=channel):
                self.assertEqual(identifiers("0.1.0", channel, 7)[0],
                                 f"VeyOS-0.1.0-{channel}-0007")

    def test_rejects_non_semver_version(self):
        for version in ("1.2", "01.2.3", "1.2.3-rc1", "v1.2.3"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                identifiers(version, "Dev", 1)

    def test_rejects_unknown_channel_and_invalid_build(self):
        with self.assertRaises(ValueError):
            identifiers("1.2.3", "Experimental", 1)
        for build in (0, -1, True):
            with self.subTest(build=build), self.assertRaises(ValueError):
                identifiers("1.2.3", "Dev", build)

    def test_build_number_consumes_reruns_and_increases_between_runs(self):
        self.assertEqual(build_number(1, 1), 1)
        self.assertEqual(build_number(1, 2), 2)
        self.assertEqual(build_number(2, 1), 10001)
        self.assertGreater(build_number(7, 1), build_number(6, 9999))

    def test_build_number_rejects_slot_overflow(self):
        with self.assertRaises(ValueError):
            build_number(1, 10000)


if __name__ == "__main__":
    unittest.main()
