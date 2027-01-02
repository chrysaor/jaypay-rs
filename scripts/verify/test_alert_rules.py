import unittest

import alert_rules

RULES = """groups:
  - name: money
    rules:
      - alert: LedgerOff
        labels:
          severity: critical
          service: money-service
        expr: max by (namespace) (ledger_difference) != 0
        annotations:
          summary: off
      - alert: WorkerPanicked
        labels:
          severity: warning
        expr: sum by (namespace, service, worker) (increase(panics_total[10m])) > 0
        annotations:
          summary: panicked
"""

DOCUMENT = """# Alerts

## Severity

| Severity | Meaning | Delivery |
| --- | --- | --- |
| `critical` | now | fast |

## The alerts

| Alert | Severity | What it means | What to do |
| --- | --- | --- | --- |
| `LedgerOff` | critical | The ledger is off. | Look. |
| `WorkerPanicked` | warning | A worker panicked. | Read the log. |
"""


class AlertRules(unittest.TestCase):
    def test_rules_with_a_severity_a_service_and_a_row_pass(self):
        self.assertEqual(alert_rules.problems(RULES, DOCUMENT), [])

    def test_a_repeated_rule_must_not_replace_its_first_definition(self):
        second = RULES[RULES.index("      - alert: WorkerPanicked"):]
        rules = RULES + second.replace("10m", "5m")
        self.assertIn("WorkerPanicked", " ".join(alert_rules.problems(rules, DOCUMENT)))

    def test_the_parsed_dev_rules_must_match_even_with_an_anchored_alert_key(self):
        groups = [{"rules": [{"alert": "LedgerOff"}, {"record": "Rate"}, {"alert": "WorkerPanicked"}]}]
        self.assertEqual([], alert_rules.render_problems(RULES, groups))
        groups[0]["rules"].append({"alert": "NewAlert"})
        rules = RULES + "      - &template alert: NewAlert\n        expr: vector(1)\n"
        self.assertIn("NewAlert", " ".join(alert_rules.render_problems(rules, groups)))

    def test_the_render_cannot_drop_or_repeat_a_rule(self):
        groups = [{"rules": [{"alert": "LedgerOff"}, {"alert": "LedgerOff"}]}]
        errors = " ".join(alert_rules.render_problems(RULES, groups))
        self.assertIn("LedgerOff", errors)
        self.assertIn("WorkerPanicked", errors)

    def test_an_alert_without_a_severity_fails(self):
        rules = RULES.replace("          severity: warning\n", "          team: money\n")
        self.assertEqual(
            alert_rules.problems(rules, DOCUMENT),
            ["infra/docker/prometheus/alerts.yml: WorkerPanicked has the severity none, not critical or warning"],
        )

    def test_an_alert_without_labels_fails_for_its_severity_and_its_service(self):
        rules = RULES.replace("        labels:\n          severity: critical\n          service: money-service\n", "")
        self.assertEqual(
            alert_rules.problems(rules, DOCUMENT),
            [
                "infra/docker/prometheus/alerts.yml: LedgerOff has the severity none, not critical or warning",
                "infra/docker/prometheus/alerts.yml: LedgerOff groups its expression without service and names no service in its labels",
            ],
        )

    def test_a_severity_other_than_the_two_fails(self):
        rules = RULES.replace("severity: critical", "severity: page")
        self.assertIn(
            "infra/docker/prometheus/alerts.yml: LedgerOff has the severity page, not critical or warning",
            alert_rules.problems(rules, DOCUMENT),
        )

    def test_an_expression_that_is_not_grouped_keeps_the_service_of_its_series(self):
        rules = RULES.replace("          service: money-service\n", "").replace("max by (namespace) (ledger_difference)", "ledger_difference")
        self.assertEqual(alert_rules.problems(rules, DOCUMENT), [])

    def test_an_alert_the_document_does_not_list_fails(self):
        document = DOCUMENT.replace("| `WorkerPanicked` | warning | A worker panicked. | Read the log. |\n", "")
        self.assertEqual(alert_rules.problems(RULES, document), ["docs/alerts.md: WorkerPanicked is not listed"])

    def test_a_row_with_another_severity_fails(self):
        document = DOCUMENT.replace("| `LedgerOff` | critical |", "| `LedgerOff` | warning |")
        self.assertEqual(alert_rules.problems(RULES, document), ["docs/alerts.md: LedgerOff is listed as warning, the rule says critical"])

    def test_a_row_of_an_alert_that_is_gone_fails(self):
        document = DOCUMENT + "| `Gone` | warning | Gone. | Nothing. |\n"
        self.assertEqual(alert_rules.problems(RULES, document), ["docs/alerts.md: Gone is listed, and infra/docker/prometheus/alerts.yml has no such alert"])


class AlertAreas(unittest.TestCase):
    def setUp(self):
        self.areas = {
            "Payouts and settlement": ["SettlementPayoutsStopped"],
            "Payments and refunds": ["FailedPaymentWasDebited"],
            "Ledger and holds": ["LedgerOff"],
            "Bank and statements": ["BankTransferNotConfirmed"],
            "Top-ups": ["WalletTopUpRunsTooLong"],
            "Remittances": ["RemittanceSweepGaveUp"],
            "Accounts and approvals": ["ApprovalWaitsLong"],
            "Events and deadlines": ["OutboxMessageWaits"],
            "Database and workers": ["WorkerPanicked", "DatabasePoolFull"],
            "Service and monitoring health": ["ServiceDown"],
        }
        self.known = {name for names in self.areas.values() for name in names}

    def test_repeated_area_keys_cannot_hide_an_assignment(self):
        with self.assertRaisesRegex(ValueError, "Top-ups"):
            alert_rules.unique_areas([("Top-ups", ["Unknown"]), ("Top-ups", ["RechargeHeldInSuspense"])])

    def test_bad_shapes_cannot_count_as_assignments(self):
        for value in (None, "WorkerPanicked", [[]]):
            self.assertTrue(alert_rules.area_problems(self.known, {"Database and workers": value}))
        self.assertTrue(alert_rules.area_problems(self.known, []))

    def test_each_rule_has_one_area(self):
        self.assertEqual([], alert_rules.area_problems(self.known, self.areas))

    def test_a_new_rule_needs_an_area(self):
        self.known.add("NewAlert")
        self.assertIn("NewAlert", " ".join(alert_rules.area_problems(self.known, self.areas)))

    def test_a_removed_rule_must_leave_its_area(self):
        self.known.remove("WorkerPanicked")
        self.assertIn("WorkerPanicked", " ".join(alert_rules.area_problems(self.known, self.areas)))

    def test_a_rule_cannot_appear_twice_in_one_area_or_across_areas(self):
        for area in ("Database and workers", "Ledger and holds"):
            with self.subTest(area=area):
                areas = {**self.areas, area: self.areas[area] + ["WorkerPanicked"]}
                self.assertIn("WorkerPanicked", " ".join(alert_rules.area_problems(self.known, areas)))

    def test_a_missing_area_fails_even_if_its_rules_move_to_another_area(self):
        self.areas["Ledger and holds"].extend(self.areas.pop("Database and workers"))
        self.assertIn("Database and workers", " ".join(alert_rules.area_problems(self.known, self.areas)))

    def test_an_empty_area_fails_even_if_all_rules_are_assigned(self):
        self.areas["Ledger and holds"].extend(self.areas["Database and workers"])
        self.areas["Database and workers"] = []
        self.assertIn("Database and workers", " ".join(alert_rules.area_problems(self.known, self.areas)))

    def test_an_unknown_area_cannot_replace_one_of_the_ten(self):
        self.areas["Other"] = self.areas.pop("Database and workers")
        self.assertIn("Other", " ".join(alert_rules.area_problems(self.known, self.areas)))


if __name__ == "__main__":
    unittest.main()
