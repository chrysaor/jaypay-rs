import json
import os
import unittest
from copy import deepcopy
from datetime import date, timedelta, timezone
from io import BytesIO, StringIO, TextIOWrapper
from unittest.mock import patch

import payment_budget


TODAY = date(2027, 1, 8)


def report(eligible=1000):
    days = [dict(date=(TODAY - timedelta(days=i)).isoformat(), eligible=eligible, decided=eligible,
                 within_2s=eligible, financial_errors=0, complete=True, reconciled=True)
            for i in range(1, 29)]
    return dict(policy="payment-28d-v1", source="synthetic", days=days)


class PaymentBudget(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.dict(os.environ))
        os.environ.pop("PAYMENT_BUDGET_ENVIRONMENT", None)

    def test_event_totals_across_the_year_boundary_are_stable_on_replay_and_reordering(self):
        data = report(0)
        data["days"][0].update(eligible=1)
        data["days"][-1].update(eligible=999999, decided=999400, within_2s=994000)
        original = deepcopy(data)
        result = payment_budget.evaluate(data, TODAY)
        self.assertEqual(result["status"], "AVAILABLE")
        self.assertEqual(result["source"], "synthetic")
        self.assertEqual(result["eligible"], 1000000)
        self.assertEqual(result["decision"], dict(good=999400, bad=600, allowed=1000, remaining=400, met=True))
        self.assertEqual(result["latency"], dict(good=994000, bad=6000, allowed=10000, remaining=4000, met=True))
        self.assertEqual(payment_budget.evaluate(data, TODAY), result)
        self.assertEqual(data, original)
        data["days"].reverse()
        self.assertEqual(payment_budget.evaluate(data, TODAY), result)
        data["source"] = "observed"
        self.assertEqual(payment_budget.evaluate(data, TODAY)["source"], "observed")

    def test_spending_the_last_error_meets_the_objective_but_exhausts_the_budget(self):
        for key, limit in (("decision", 28), ("latency", 280)):
            for over in (-1, 0, 1):
                with self.subTest(key=key, over=over):
                    data = report()
                    good = 1000 - limit - over
                    data["days"][0]["within_2s"] = good
                    if key == "decision":
                        data["days"][0]["decided"] = good
                    result = payment_budget.evaluate(data, TODAY)
                    self.assertEqual(result["status"], "AVAILABLE" if over < 0 else "EXHAUSTED")
                    self.assertEqual(result[key]["remaining"], -over)
                    self.assertIs(result[key]["met"], over <= 0)

    def test_fractional_allowances_round_down_even_with_no_errors(self):
        data = report(0)
        data["days"][0].update(eligible=999, decided=999, within_2s=999)
        result = payment_budget.evaluate(data, TODAY)
        self.assertEqual(result["status"], "EXHAUSTED")
        self.assertEqual(result["decision"]["allowed"], 0)
        self.assertIs(result["decision"]["met"], True)
        self.assertEqual(result["latency"]["allowed"], 9)

    def hold(self, data):
        self.assertEqual(payment_budget.evaluate(data, TODAY)["status"], "HOLD")

    def test_only_the_last_28_complete_dates_count(self):
        data = report()
        days = data["days"]
        for invalid in (days[:-1], days + days[:1], days[:-1] + days[:1], [], None):
            self.hold(data | {"days": invalid})
        for invalid in ("2027-01-08", "2027-01-09", "20270107", "2027-02-30", None):
            self.hold(data | {"days": [days[0] | {"date": invalid}] + days[1:]})
        self.assertEqual(payment_budget.evaluate(data, TODAY + timedelta(days=1))["status"], "HOLD")
        self.hold(report(0))

    def test_bad_counts_and_unverified_days_hold(self):
        for change in (dict(complete=False), dict(complete=1), dict(reconciled=False), dict(reconciled=1),
                       dict(eligible=1000.0), dict(eligible="1000"), dict(decided=1001),
                       dict(decided=999), dict(within_2s=1001), dict(within_2s=True), dict(within_2s=-1),
                       dict(financial_errors=False), dict(financial_errors=-1), dict(extra=1)):
            with self.subTest(change=change):
                data = report()
                data["days"][11].update(change)
                self.hold(data)

    def test_missing_fields_and_unknown_reports_hold(self):
        for change in (dict(policy="other"), dict(source="mixed"), dict(extra=1)):
            self.hold(report() | change)
        for key in report():
            data = report()
            del data[key]
            self.hold(data)
        for key in report()["days"][0]:
            data = report()
            del data["days"][0][key]
            self.hold(data)

    def test_one_financial_error_stops_even_an_incomplete_unreconciled_report(self):
        data = report()
        data["days"][-1]["financial_errors"] = 1
        self.assertEqual(payment_budget.evaluate(data, TODAY)["status"], "STOP")
        data["days"].pop(0)
        data["days"][0]["reconciled"] = False
        self.assertEqual(payment_budget.evaluate(data, TODAY)["status"], "STOP")

    def check_command(self, raw, status, code):
        with TextIOWrapper(BytesIO(raw)) as stream, patch("sys.stdin", stream), \
                patch("sys.stdout", new_callable=StringIO) as output, patch("sys.stderr", new_callable=StringIO) as errors, \
                patch("payment_budget.datetime.datetime") as clock:
            clock.now.return_value.date.return_value = TODAY
            self.assertEqual(payment_budget.main(), code)
            self.assertEqual(errors.getvalue(), "")
            self.assertNotIn("private-marker", output.getvalue())
            result = json.loads(output.getvalue())
            self.assertEqual(result["status"], status)
            self.assertEqual(result["mode"], "shadow")
            if status == "AVAILABLE":
                clock.now.assert_called_once_with(timezone.utc)
                self.assertEqual(result["start"], "2026-12-11")
                self.assertEqual(result["end_exclusive"], "2027-01-08")
            return result

    def measured(self):
        data = report() | {"source": "observed", "policy": "payment-28d-v2"}
        for day in data["days"]:
            day.update(environment="prod", source="observed",
                       expected={"pod-a": [0, 86400], "pod-b": [0, 40000], "pod-c": [39000, 86400]})
            day["covered"] = deepcopy(day["expected"])
        return data

    def test_observed_counts_without_replica_evidence_cannot_report_available(self):
        self.hold(report() | {"source": "observed"})

    def test_same_totals_with_missing_or_extra_pod_time_hold(self):
        for replica, interval in (("pod-b", [0, 39999]), ("pod-c", [38999, 86400]),
                                  ("pod-a", [False, 86400]), ("pod-a", [0, 86400.0])):
            data = self.measured()
            data["days"][0]["covered"][replica] = interval
            self.assertEqual(payment_budget.evaluate(data, TODAY, "prod")["status"], "HOLD")
        for key in ("covered", "expected"):
            data = self.measured()
            pods = data["days"][0][key]
            pods["pod-d"] = pods.pop("pod-b")
            self.assertEqual(payment_budget.evaluate(data, TODAY, "prod")["status"], "HOLD")

    def test_even_matching_inventories_cannot_leave_an_empty_interval(self):
        for interval in ([], [0, 0], [0, 86401], [-1, 86400], [0, 86399], [1, 86400], [0, True], None):
            data = self.measured()
            day = data["days"][0]
            day["expected"] = day["covered"] = {"pod-a": interval}
            self.assertEqual(payment_budget.evaluate(data, TODAY, "prod")["status"], "HOLD")
        data = self.measured()
        day = data["days"][0]
        day["expected"] = day["covered"] = {"pod-b": [0, 40000], "pod-c": [40001, 86400]}
        self.assertEqual(payment_budget.evaluate(data, TODAY, "prod")["status"], "HOLD")
        day["covered"]["pod-c"][0] = 40000
        self.assertEqual(payment_budget.evaluate(data, TODAY, "prod")["status"], "AVAILABLE")

    def test_target_comes_from_the_operator_and_every_day_must_agree(self):
        data = self.measured()
        for target in (None, "", "dev", "staging", "private-marker"):
            self.assertEqual(payment_budget.evaluate(data, TODAY, target)["status"], "HOLD")
        for change in (dict(environment="dev"), dict(source="synthetic"), dict(environment=None),
                       dict(expected={}), dict(covered=[]), dict(covered={"": [0, 86400]})):
            mixed = deepcopy(data)
            mixed["days"][3].update(change)
            self.assertEqual(payment_budget.evaluate(mixed, TODAY, "prod")["status"], "HOLD")
        self.assertEqual(payment_budget.evaluate(report(), TODAY, "prod")["status"], "HOLD")
        result = payment_budget.evaluate(data, TODAY, "prod")
        self.assertEqual(result["environment"], "prod")
        self.assertEqual(result["policy"], "payment-28d-v2")
        self.assertEqual(result["decision"], payment_budget.evaluate(report(), TODAY)["decision"])
        data["days"].reverse()
        self.assertEqual(payment_budget.evaluate(data, TODAY, "prod"), result)
        data["days"][0]["financial_errors"] = 1
        self.assertEqual(payment_budget.evaluate(data, TODAY, "dev")["status"], "STOP")

    def test_measured_command_rejects_duplicate_pods_and_wrong_environment(self):
        valid = json.dumps(self.measured()).encode()
        with patch.dict("os.environ", PAYMENT_BUDGET_ENVIRONMENT="prod"):
            self.check_command(valid, "AVAILABLE", 0)
            self.check_command(valid.replace(b'"pod-a":', b'"pod-a":[0,1],"pod-a":'), "HOLD", 1)
        with patch.dict("os.environ", PAYMENT_BUDGET_ENVIRONMENT="private-marker"):
            self.check_command(valid, "HOLD", 1)

    def test_a_conflicting_daily_source_cannot_label_a_financial_stop_synthetic(self):
        data = self.measured()
        data["source"] = "synthetic"
        data["days"][0]["financial_errors"] = 1
        result = payment_budget.evaluate(data, TODAY, "prod")
        self.assertEqual(result["status"], "STOP")
        self.assertNotIn("source", result)

    def test_command_labels_stops_and_holds_only_with_known_sources(self):
        for source in ("synthetic", "observed", "private-marker"):
            data = report() | {"source": source}
            data["days"].pop()
            for errors, status in [(0, "HOLD"), (1, "STOP")]:
                data["days"][0]["financial_errors"] = errors
                result = self.check_command(json.dumps(data).encode(), status, 1)
                self.assertEqual(result.get("source"), None if source == "private-marker" else source)

    def test_command_does_not_echo_input_or_approve_ambiguous_evidence(self):
        valid = json.dumps(report()).encode()
        duplicate = valid.replace(b'"financial_errors": 0', b'"financial_errors": 1, "financial_errors": 0')
        unexpected = json.dumps(report() | {"private-marker": "private-marker"}).encode()
        for raw in (valid[:-1], b"\xffprivate-marker", duplicate, unexpected, valid.ljust(65537)):
            self.check_command(raw, "HOLD", 1)
        self.check_command(valid.ljust(65536), "AVAILABLE", 0)

    def test_command_returns_failure_for_stops_and_exhausted_budgets(self):
        data = report()
        data["days"][4]["within_2s"] = 0
        self.check_command(json.dumps(data).encode(), "EXHAUSTED", 1)
        data["days"][4]["financial_errors"] = 1
        self.check_command(json.dumps(data).encode(), "STOP", 1)
