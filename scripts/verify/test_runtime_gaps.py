import unittest
from copy import deepcopy

from runtime_reports import evaluate
from test_runtime_inventory import AMD, ARM, fixture
from test_runtime_reports import FIXED, NOW, scan


class RuntimeGaps(unittest.TestCase):
    def setUp(self):
        self.amd = scan(AMD, "amd64")
        self.arm = scan(ARM, "arm64")

    def compare(self, *records, daily=()):
        data = dict(fixture(), daily=list(daily), reports=list(records))
        result = evaluate(data, NOW, '{"exceptions":[]}', "0.76.2")
        self.assertTrue(all(type(value) in (int, bool) for value in result.values()))
        self.assertEqual(result["scan_targets"], 2)
        return result

    def gap(self, *records):
        result = self.compare(*records)
        self.assertFalse(result["complete"])
        self.assertEqual(result["scan_errors"], 1)
        self.assertEqual(result.get("covered_targets"), 1)
        return result

    def test_missing_report_is_distinct_from_a_clean_scan(self):
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        result = self.gap(self.amd, deepcopy(self.amd))
        self.assertEqual(result["missing_reports"], 1)
        self.assertEqual(result["blocked"], 1)
        self.assertEqual(result["db_errors"], 0)
        self.assertEqual(result["scanner_errors"], 0)
        self.assertEqual(result["invalid_reports"], 0)

    def test_no_reports_leave_both_targets_uncovered(self):
        result = self.compare()
        self.assertFalse(result["complete"])
        self.assertEqual(result["missing_reports"], 2)
        self.assertEqual(result["covered_targets"], 0)

    def test_unavailable_database_and_scanner_without_report(self):
        failure = dict(fixture()["descriptors"][1], exit_code=1)
        for db in (False, True):
            record = dict(failure, failure="database") if db else failure
            with self.subTest(db=db):
                result = self.gap(self.amd, record, deepcopy(record))
                self.assertEqual(result["db_errors"], int(db))
                self.assertEqual(result["scanner_errors"], int(not db))
                self.assertEqual(result["missing_reports"], 0)
        fresh = self.compare(self.arm, self.amd)
        self.assertTrue(fresh["complete"])
        self.assertEqual(fresh["covered_targets"], 2)
        self.assertEqual(fresh["db_errors"], 0)
        self.assertEqual(fresh["scanner_errors"], 0)

    def test_database_evidence_must_cover_the_report_and_evaluation(self):
        for changes in (None, dict(Version=3), dict(NextUpdate=NOW.isoformat()),
                        dict(UpdatedAt="unavailable"), dict(UpdatedAt="2026-12-28T00:00:00Z")):
            record = deepcopy(self.arm)
            if changes is None:
                del record["db"]
            else:
                record["db"].update(changes)
            with self.subTest(changes=changes):
                result = self.gap(self.amd, record)
                self.assertEqual(result["db_errors"], 1)
                self.assertEqual(result["scanner_errors"], 0)
                self.assertEqual(result["missing_reports"], 0)

    def test_conflicting_reports_cannot_supply_coverage_in_either_order(self):
        changed = deepcopy(self.arm)
        changed["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        for pair in ((self.arm, changed), (changed, self.arm)):
            result = self.gap(self.amd, *pair)
            self.assertEqual(result["invalid_reports"], 1)
            self.assertEqual(result["blocked"], 1)

    def test_successful_retry_cannot_hide_a_failed_attempt_in_same_batch(self):
        failure = dict(fixture()["descriptors"][1], exit_code=1, failure="database")
        self.arm["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        for pair in ((self.arm, failure), (failure, self.arm)):
            result = self.gap(self.amd, *pair)
            self.assertEqual(result["db_errors"], 1)
            self.assertEqual(result["missing_reports"], 0)
            self.assertEqual(result["blocked"], 1)

    def test_daily_errors_and_foreign_reports_do_not_reduce_target_coverage(self):
        foreign = dict(self.arm, name="other/repo")
        for daily, extra in (([{}], []), ([], [foreign]), ([], [{}])):
            with self.subTest(daily=daily, extra=extra):
                result = self.compare(self.amd, self.arm, *extra, daily=daily)
                self.assertFalse(result["complete"])
                self.assertEqual(result["scan_errors"], 1)
                self.assertEqual(result["covered_targets"], 2)
                for key in ("missing_reports", "invalid_reports", "db_errors", "scanner_errors"):
                    self.assertEqual(result[key], 0)

    def test_boolean_exit_code_cannot_duplicate_a_valid_attempt(self):
        for code in (False, True):
            with self.subTest(code=code):
                result = self.gap(self.amd, self.arm, dict(self.arm, exit_code=code))
                self.assertEqual(result["invalid_reports"], 1)
                self.assertEqual(result["scanner_errors"], 0)

    def test_invalid_failure_labels_are_not_scanner_or_database_errors(self):
        for label in ("scanner", "unknown", None, []):
            with self.subTest(label=label):
                record = dict(fixture()["descriptors"][1], exit_code=1, failure=label)
                result = self.gap(self.amd, record)
                self.assertEqual(result["invalid_reports"], 1)
                self.assertEqual(result["db_errors"], 0)
                self.assertEqual(result["scanner_errors"], 0)

    def test_invalid_scanner_report_is_not_a_database_outage(self):
        self.arm["report"]["CreatedAt"] = "bad timestamp"
        result = self.gap(self.amd, self.arm)
        self.assertEqual(result["invalid_reports"], 1)
        self.assertEqual(result["db_errors"], 0)

    def test_success_cannot_carry_an_explicit_failure(self):
        result = self.gap(self.amd, dict(self.arm, failure="database"))
        self.assertEqual(result["invalid_reports"], 1)
