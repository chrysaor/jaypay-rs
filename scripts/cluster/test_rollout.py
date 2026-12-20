import json
import unittest
from copy import deepcopy
from io import StringIO
from unittest.mock import patch

import rollout


def cohort(revision, digit):
    return dict(revision=revision, digest="sha256:" + digit * 64, requests=200, errors=2,
                payments=100, decisions=99, timely=95, financial_errors=0)


def report():
    return dict(environment="dev", policy="dev-v1", start=820, end=1000, reconciled=True,
                baseline=cohort("6d5f7c8b9d", "a"), candidate=cohort("7d5f7c8b9d", "b"))


class Rollout(unittest.TestCase):
    def test_exact_limits_pass_on_replay_without_changing_the_evidence(self):
        evidence = report()
        original = deepcopy(evidence)
        for now in (1000, 1000, 1060):
            self.assertEqual(rollout.judge(evidence, now), "PASS")
            self.assertEqual(evidence, original)
        self.assertEqual(rollout.judge(evidence, 1061), "HOLD")

    def test_only_complete_fresh_dev_evidence_is_eligible(self):
        for change in (dict(start=821), dict(end=1001), dict(start="820"), dict(end=None),
                       dict(environment="prod"), dict(policy="dev-v2"), dict(reconciled=False),
                       dict(reconciled=1), dict(baseline=None), dict(candidate=[])):
            with self.subTest(change=change):
                self.assertEqual(rollout.judge(report() | change, 1000), "HOLD")
        for key in report():
            with self.subTest(missing=key):
                evidence = report()
                del evidence[key]
                self.assertEqual(rollout.judge(evidence, 1000), "HOLD")

    def test_the_same_revision_or_image_cannot_be_its_own_control(self):
        for key in ("revision", "digest"):
            with self.subTest(key=key):
                evidence = report()
                evidence["candidate"][key] = evidence["baseline"][key]
                self.assertEqual(rollout.judge(evidence, 1000), "HOLD")

    def check_both(self, expected, *changes):
        for side in ("baseline", "candidate"):
            for change in changes:
                with self.subTest(side=side, change=change):
                    evidence = report()
                    evidence[side].update(change)
                    self.assertEqual(rollout.judge(evidence, 1000), expected)

    def test_each_cohort_needs_enough_samples(self):
        self.check_both("HOLD", dict(requests=199, errors=0), dict(payments=99))

    def test_inconsistent_or_malformed_measurements_hold(self):
        self.check_both("HOLD", dict(payments=300, decisions=300, timely=300), dict(errors=-1), dict(errors=False), dict(requests=200.0),
                        dict(decisions=101), dict(timely=100), dict(errors=201),
                        dict(revision="bad/hash"), dict(digest="sha256:abc"),
                        dict(financial_errors=None), dict(payments="100"))

    def test_one_more_failure_in_either_cohort_stops_the_rehearsal(self):
        self.check_both("STOP", dict(errors=3), dict(decisions=98), dict(timely=94),
                        dict(financial_errors=1), dict(requests=299, errors=3))

    def test_a_money_error_takes_priority_over_incomplete_and_stale_evidence(self):
        for side, other in (("baseline", "candidate"), ("candidate", "baseline")):
            with self.subTest(side=side):
                evidence = report()
                evidence[side].update(financial_errors=1, requests=1, errors=0)
                del evidence[other]
                evidence["reconciled"] = False
                self.assertEqual(rollout.judge(evidence, 1061), "STOP")

    def test_the_command_rejects_partial_and_ambiguous_evidence(self):
        valid = json.dumps(report())
        duplicate = valid.replace('"financial_errors": 0', '"financial_errors": 1, "financial_errors": 0')
        harm = valid.replace('"financial_errors": 0', '"financial_errors": 1')
        for raw, status, verdict in ((valid, 0, "PASS"), (valid[:-1], 2, "HOLD"),
                                     (duplicate, 2, "HOLD"), (harm, 1, "STOP")):
            with self.subTest(verdict=verdict), patch("sys.stdin", StringIO(raw)), \
                    patch("sys.stdout", new_callable=StringIO) as output, patch("time.time", return_value=1000):
                self.assertEqual(rollout.main(), status)
                self.assertIn(verdict, output.getvalue())
