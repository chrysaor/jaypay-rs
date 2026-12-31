from copy import deepcopy
import unittest
from uuid import uuid4

from runtime_intake import revision, target_key
from runtime_multi import check_report, classify
from runtime_shared import SCANNER, options
from test_runtime_coverage import sample as coverage_sample
from test_runtime_plan import NOW, report_for, request


def sample():
    scope, initial, reference, _, ledger, marker, target = coverage_sample()
    a = dict(request("daily"), **target)
    del a["proof"]
    a.update(batch="lab", scanner=SCANNER.split("@")[1])
    b = dict(deepcopy(a), child="sha256:" + "1" * 64, config="sha256:" + "2" * 64)
    c = dict(deepcopy(a), child="sha256:" + "3" * 64, config="sha256:" + "4" * 64)
    plans = dict(A=a, B=b, C=c)
    for plan in plans.values():
        plan["profile"] = "sha256:" + revision(options("os")[:-1] + [plan["repo"] + "@" + plan["child"]])
    instance = ["c", "regular", "app", "containerd://" + "d" * 64, 0, c["repo"], c["child"],
                c["config"], c["platform"], c["variant"]]
    ledger.append(instance)
    reference.insert(-1, dict(kind="ADDED", version="rv-c", uid="c", nonce="", instances=[instance.copy()]))
    reports, receipts = {}, {}
    for name in ("daily:A", "daily:B", "runtime:A", "runtime:C"):
        source, image = name.split(":")
        plan = plans[image]
        report = deepcopy(report_for(plan, None))
        report["ArtifactName"] = plan["repo"] + "@" + plan["child"]
        report["Metadata"]["RepoDigests"] = [report["ArtifactName"]]
        if image == "C":
            report["Results"][0]["Vulnerabilities"] = []
        reports[name] = report
        receipts[name] = dict(source=source, attempt=uuid4().hex, inputs=revision(plan), report=revision(report),
                              exit_code=0, supported=True)
    return scope, initial, reference, deepcopy(reference), ledger, marker, plans, reports, receipts, NOW


class Multi(unittest.TestCase):
    def setUp(self):
        self.plans, self.reports, self.receipts, self.now = sample()[6:]
        self.plan = self.plans["C"]
        self.report = self.reports["runtime:C"]
        self.receipt = self.receipts["runtime:C"]

    def check(self):
        return check_report(self.plan, "runtime", self.report, self.receipt, self.now)

    def test_equal_launch_times_and_zero_findings(self):
        for name, report in self.reports.items():
            source, image = name.split(":")
            self.assertEqual(report["CreatedAt"], self.now.isoformat())
            result = check_report(self.plans[image], source, report, self.receipts[name], self.now)
            self.assertEqual(len(result["findings"]), 0 if image == "C" else 1)
            self.assertTrue(result["metadata"])
        del self.report["Results"][0]["Vulnerabilities"]
        self.receipt["report"] = revision(self.report)
        self.assertEqual(self.check()["findings"], [])

    def test_without_os_evidence_zero_is_unproven(self):
        row = self.report["Results"][0]
        for results in (None, [], [dict(row, Vulnerabilities=None)], [dict(row, Class="lang-pkgs")]):
            with self.subTest(results=results), self.assertRaises(ValueError):
                self.report["Results"] = results
                self.receipt["report"] = revision(self.report)
                self.check()
        del self.report["Results"]
        self.receipt["report"] = revision(self.report)
        with self.assertRaises(ValueError):
            self.check()

    def test_receipt_requires_a_unique_launch_identity_and_supported_success(self):
        for changes in (dict(attempt="bad"), dict(source="daily"), dict(exit_code=1), dict(exit_code=False),
                        dict(supported=False), dict(supported=1), dict(report=revision({}))):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                check_report(self.plan, "runtime", self.report, dict(self.receipt, **changes), self.now)

    def test_receipt_cannot_move_to_another_scope_or_image(self):
        for plan in (self.plans["A"], dict(self.plan, scope="new"), dict(self.plan, epoch=2)):
            with self.subTest(scope=plan["scope"]), self.assertRaises(ValueError):
                check_report(plan, "runtime", self.report, self.receipt, self.now)
        self.report = self.reports["runtime:A"]
        self.receipt["report"] = revision(self.report)
        with self.assertRaises(ValueError):
            self.check()

    def test_stale_db_cannot_prove_zero(self):
        self.plan["db"]["NextUpdate"] = self.now.isoformat()
        self.receipt["inputs"] = revision(self.plan)
        with self.assertRaises(ValueError):
            self.check()

    def test_runtime_set_is_independent_of_daily_and_replica_count(self):
        args = sample()[:7]
        self.assertEqual(classify(*args), [])
        for trace in args[2:4]:
            trace.pop(-2)
        args[4].pop()
        with self.assertRaises(ValueError):
            classify(*args)

    def test_listed_child_with_wrong_configuration_is_not_unlisted(self):
        args = sample()[:7]
        other = args[6]["B"]["config"]
        for trace in args[2:4]:
            trace[-2]["instances"][0][7] = other
        args[4][-1][7] = other
        with self.assertRaises(ValueError):
            classify(*args)

    def test_inventory_requires_verified_identity(self):
        args = sample()[:7]
        row = args[4][-1].copy()
        row[0], row[3] = "unlisted", "containerd://" + "e" * 64
        row[6:8] = ["sha256:" + "5" * 64, "sha256:" + "6" * 64]
        args[4].append(row)
        for trace in args[2:4]:
            trace.insert(-1, dict(kind="ADDED", version="rv-u", uid=row[0], nonce="", instances=[row.copy()]))
        self.assertEqual(classify(*args), [target_key((row[5], row[6], row[8]))])
        for child, config in ((row[6], ""), (row[6], row[6]), (self.plans["A"]["config"], row[7]),
                              (row[6], self.plans["C"]["child"])):
            with self.subTest(child=child, config=config), self.assertRaises(ValueError):
                for trace in args[2:4]:
                    trace[-2]["instances"][0][6:8] = [child, config]
                row[6:8] = [child, config]
                classify(*args)

    def test_distinct_failure_causes(self):
        for changes, reason in ((dict(exit_code=1), "scanner_errors"),
                                (dict(exit_code=1, failure="database"), "db_errors"),
                                (dict(supported=False), "unsupported"), (dict(inputs=""), "invalid_reports")):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, f"^{reason}$"):
                check_report(self.plan, "runtime", self.report, dict(self.receipt, **changes), self.now)

    def test_profile_must_select_the_planned_image(self):
        plan = dict(self.plans["B"], profile=self.plans["A"]["profile"])
        receipt = dict(self.receipts["daily:B"], inputs=revision(plan))
        with self.assertRaises(ValueError):
            check_report(plan, "daily", self.reports["daily:B"], receipt, self.now)

    def test_end_of_life_os_with_no_findings_is_unsupported(self):
        self.report["Metadata"]["OS"] = dict(Family="alpine", Name="3.10", EOSL=True)
        self.receipt["report"] = revision(self.report)
        with self.assertRaisesRegex(ValueError, "^unsupported$"):
            self.check()

    def test_end_of_life_os_with_findings_cannot_prove_coverage(self):
        report = self.reports["daily:B"]
        report["Metadata"]["OS"] = dict(Family="alpine", Name="3.10", EOSL=True)
        receipt = dict(self.receipts["daily:B"], report=revision(report))
        with self.assertRaisesRegex(ValueError, "^unsupported$"):
            check_report(self.plans["B"], "daily", report, receipt, self.now)

    def test_failed_launch_without_report_preserves_the_reason(self):
        for failure, reason in (({}, "scanner_errors"), (dict(failure="database"), "db_errors")):
            receipt = dict(self.receipt, exit_code=1, **failure)
            del receipt["report"]
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, f"^{reason}$"):
                check_report(self.plan, "runtime", None, receipt, self.now)
