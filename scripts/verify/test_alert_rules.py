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


if __name__ == "__main__":
    unittest.main()
