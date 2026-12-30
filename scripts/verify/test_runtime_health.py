from contextlib import redirect_stderr, redirect_stdout
from datetime import timedelta
from io import StringIO
import unittest

from runtime_health import Slot, observe, payload
from runtime_health_replay import main
from test_runtime_reports import NOW


class Health(unittest.TestCase):
    def test_missing_even_when_sweep_reports_progress(self):
        slots = [Slot(name, {}, {}, NOW - timedelta(hours=1), NOW) for name in ("a", "b")]
        rows = {"a": ["sealed", False]}
        self.assertEqual(observe(slots, NOW, NOW, rows), {"missing_slot"})
        rows["b"] = ["held", False]
        self.assertEqual(observe(slots, NOW, NOW, rows), {"pending"})
        rows["b"] = ["held", True]
        self.assertEqual(observe(slots, NOW, NOW, rows), set())
        self.assertEqual(observe(slots, NOW, None, rows), {"silent"})
        self.assertEqual(observe(slots, NOW, NOW, None), {"storage"})
        self.assertEqual(observe(slots, NOW, NOW, {}), {"missing_slot"})

    def test_public_shape(self):
        self.assertEqual(payload(), {"title": "Image scan incomplete", "batches": 1,
                                     "link": "https://private.invalid/scan-health",
                                     "allowed_mentions": {"parse": []}})

    def test_public_output_excludes_private_data(self):
        def failed():
            raise ValueError("PRIVATE-CANARY")

        totals = dict(issues=1, alerts=2, detection_ms=12, recovery_ms=34)
        for runner, code in ((failed, 1), (lambda: dict(totals, error="PRIVATE-CANARY"), 1),
                             (lambda: totals, 0)):
            out, err = StringIO(), StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(main(runner), code)
            self.assertFalse("PRIVATE-CANARY" in out.getvalue() + err.getvalue())
            self.assertEqual(bool(err.getvalue()), bool(code))
            self.assertEqual(bool(out.getvalue()), not code)
