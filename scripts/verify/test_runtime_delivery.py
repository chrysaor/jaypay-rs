import json
import unittest
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from threading import Barrier

from runtime_delivery import Book
from test_runtime_inventory import AMD, ARM, OTHER, fixture
from test_runtime_reports import FIXED, NOW, daily_finding, scan


class RuntimeDelivery(unittest.TestCase):
    def setUp(self):
        self.book = Book()
        self.data = dict(fixture(), reports=[scan(AMD, "amd64"), scan(ARM, "arm64")], daily=[daily_finding()])
        self.data["reports"][0]["report"]["Results"][0]["Vulnerabilities"] = [FIXED]

    def plan(self, batch="first"):
        return self.book.plan(batch, self.data, NOW, json.dumps({"exceptions": []}), "0.76.2")

    def claim(self, batch="first", category="release", worker="daily"):
        return self.book.claim(batch, category, worker)

    def test_replicas_reordered_reports_and_daily_retry_share_an_issue_and_alert(self):
        self.assertTrue(self.plan())
        issue = self.claim()
        self.assertIs(type(issue), int)
        self.data["reports"].reverse()
        self.data["reports"].append(deepcopy(self.data["reports"][1]))
        self.data["daily"].append(daily_finding())
        self.data["pages"][0]["items"].reverse()
        self.assertTrue(self.plan())
        self.assertIsNone(self.claim(worker="runtime"))
        self.assertTrue(self.book.confirm(issue))
        alert = self.claim(worker="runtime")
        self.assertIs(type(alert), int)
        self.assertNotEqual(issue, alert)
        self.assertIsNone(self.claim())
        self.assertTrue(self.book.confirm(alert))
        self.assertTrue(self.plan())
        self.assertIsNone(self.claim())

    def test_second_batch_waits_for_issue_confirmation_then_receives_its_own_alert(self):
        self.assertTrue(self.plan())
        self.assertTrue(self.plan("next"))
        issue = self.claim(worker="runtime")
        self.assertIsNone(self.claim("next"))
        self.assertTrue(self.book.confirm(issue))
        first, second = self.claim(), self.claim("next")
        self.assertEqual(len({issue, first, second}), 3)
        for attempt in (first, second):
            self.assertTrue(self.book.confirm(attempt))
        self.assertIsNone(self.claim())
        self.assertIsNone(self.claim("next"))

    def test_recovery_requires_absence_and_fencing_and_rejects_stale_receipts(self):
        self.assertTrue(self.plan())
        for _ in range(2):
            attempt = self.claim()
            for absent, fenced in ((False, False), (False, True), (True, False)):
                self.assertFalse(self.book.release(attempt, absent=absent, fenced=fenced))
                self.assertIsNone(self.claim(worker="runtime"))
            self.assertTrue(self.book.release(attempt, absent=True, fenced=True))
            replacement = self.claim(worker="runtime")
            self.assertNotEqual(attempt, replacement)
            self.assertFalse(self.book.confirm(attempt))
            self.assertFalse(self.book.release(attempt, absent=True, fenced=True))
            self.assertIsNone(self.claim())
            self.assertTrue(self.book.confirm(replacement))
        self.assertIsNone(self.claim())

    def test_same_counts_and_other_package_cannot_replace_batch(self):
        self.assertTrue(self.plan())
        self.data["daily"][0]["blocked"][0]["package"] = "other-package"
        self.data["reports"][0]["report"]["Results"][0]["Vulnerabilities"] = [dict(FIXED, PkgName="other-package")]
        self.assertFalse(self.plan())
        self.assertIsNone(self.claim())

    def test_incomplete_coverage_and_clean_batch_have_no_claims(self):
        self.data["reports"].pop()
        self.assertFalse(self.plan())
        self.assertIsNone(self.claim())
        self.data.update(reports=[scan(AMD, "amd64"), scan(ARM, "arm64")], daily=[])
        self.assertTrue(self.plan("clean"))
        self.assertIsNone(self.claim("clean"))

    def test_third_party_and_release_categories_have_independent_claims(self):
        third = dict(name="registry.example.test/team/base", digest=OTHER, platform="linux/amd64")
        self.data["third_party"].append(third)
        self.data["daily"].append(dict(daily_finding(), **third))
        self.assertTrue(self.plan())
        for _ in range(2):
            release = self.claim()
            other = self.claim(category="third-party")
            self.assertNotEqual(release, other)
            self.assertTrue(self.book.confirm(other))
            self.assertTrue(self.book.confirm(release))
        self.assertIsNone(self.claim())
        self.assertIsNone(self.claim(category="third-party"))

    def test_six_reports_share_one_notice(self):
        from runtime_delivery_replay import replay

        self.assertEqual(replay(), dict(rows=294, blocked=49, issues=1, alerts=1, pending=0))

    def test_simultaneous_workers_share_each_attempt(self):
        self.assertTrue(self.plan())
        start = Barrier(2, timeout=5)

        def compete(worker):
            start.wait()
            return self.claim(worker=worker)

        with ThreadPoolExecutor(max_workers=2) as workers:
            for _ in range(2):
                results = list(workers.map(compete, ("daily", "runtime"), timeout=10))
                self.assertEqual(results.count(None), 1)
                attempt, = (result for result in results if result is not None)
                self.assertTrue(self.book.confirm(attempt))
        self.assertIsNone(self.claim())
        self.assertEqual(self.book.counts(), dict(issues=1, alerts=1, pending=0, blocked=1))

    def test_boolean_cannot_confirm_or_release_the_first_attempt(self):
        self.assertTrue(self.plan())
        attempt = self.claim()
        self.assertFalse(self.book.confirm(True))
        self.assertFalse(self.book.release(True, absent=True, fenced=True))
        self.assertIsNone(self.claim(worker="runtime"))
        self.assertTrue(self.book.confirm(attempt))

    def test_incomplete_retry_holds_a_previously_valid_batch(self):
        self.assertTrue(self.plan())
        self.assertTrue(self.book.confirm(self.claim()))
        missing = self.data["reports"].pop()
        self.assertFalse(self.plan())
        self.assertIsNone(self.claim())
        self.data["reports"].append(missing)
        self.assertFalse(self.plan())
        self.assertIsNone(self.claim(worker="runtime"))
