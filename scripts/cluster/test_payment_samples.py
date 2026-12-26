import unittest
from math import comb
from pathlib import Path


def meets_bound(n, failures):
    tail = sum(comb(n, k) * 999 ** (n - k) for k in range(failures + 1))
    return 20 * tail <= 1000 ** n


class PaymentSamples(unittest.TestCase):
    def test_fixed_plans_in_the_runbook(self):
        path = Path(__file__).resolve().parents[2] / "docs/runbooks/payment-budget.md"
        lines = path.read_text(encoding="utf-8").splitlines()
        start = lines.index("| Allowed failures | Exact minimum | Planned payments | 1% | 5% | 25% | 50% |") + 2
        for failures in range(4):
            with self.subTest(failures=failures):
                row = [int(value) for value in lines[start + failures].split("|")[1:-1]]
                allowed, minimum, planned, *seconds = row
                self.assertEqual(allowed, failures)
                self.assertTrue(meets_bound(minimum, allowed))
                self.assertFalse(meets_bound(minimum - 1, allowed))
                self.assertEqual(planned, max(3000, minimum))
                self.assertEqual(len(seconds), 4)
                for share, elapsed in zip((1, 5, 25, 50), seconds):
                    self.assertGreaterEqual(elapsed, 900)
                    self.assertGreaterEqual(elapsed * share, planned * 10)
                    self.assertTrue(elapsed == 900 or (elapsed - 1) * share < planned * 10)
