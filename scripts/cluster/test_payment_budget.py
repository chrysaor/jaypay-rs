import json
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
