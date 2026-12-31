import unittest
from copy import deepcopy
from unittest.mock import patch

import runtime_shared as shared
from test_runtime_reports import FIXED, scan


class Comparison(unittest.TestCase):
    def setUp(self):
        self.report = scan(shared.CHILD, "arm64")["report"]
        self.report["Results"][0]["Vulnerabilities"] = [FIXED]
        self.record = dict(daily=self.report, runtime=deepcopy(self.report), launches=1, accepted=1,
                           daily_id="one", runtime_id="one")

    def test_same_scan_requires_equal_full_findings(self):
        self.assertEqual(len(shared.compare(self.record, True)), 1)
        self.record["runtime"]["Results"][0]["Vulnerabilities"].append(dict(FIXED, Severity="LOW", PkgName="extra"))
        with self.assertRaises(ValueError):
            shared.compare(self.record, True)

    def test_equal_counts_do_not_prove_one_scan(self):
        for change in (dict(daily_id="other"), dict(launches=2), dict(accepted=2)):
            with self.assertRaises(ValueError):
                shared.compare(dict(self.record, **change), True)
        with self.assertRaises(ValueError):
            shared.compare(self.record, False)

    def test_reject_unverified_archive_before_parsing(self):
        with self.assertRaises(ValueError):
            shared.archive(b"unverified")

    def test_profile_and_volume_fail_closed(self):
        self.assertNotEqual(shared.profile("os"), shared.profile("os,library"))
        with patch("subprocess.run", side_effect=AssertionError):
            for name in ("", "/root", "default", "jp1021-abc123:/bad", "jp1021-123456\nextra"):
                with self.assertRaises(ValueError):
                    shared.run(name)
