import json
import unittest
from copy import deepcopy

from operator_guard import BOOTSTRAP, PINNED, cases, policies, verify


class Admission(unittest.TestCase):
    def test_bootstrap_only_replaces_exact_defaults(self):
        self.assertEqual((len(BOOTSTRAP), len(PINNED)), (14, 24))
        self.assertEqual(BOOTSTRAP["trivy.tag"], "0.77.0")
        self.assertIn("@sha256:", PINNED["trivy.tag"])
        self.assertTrue(any(c["allow"] and c["object"].get("data") == BOOTSTRAP for c in cases()))

    def test_policy_drift_blocks_grants(self):
        expected = policies()
        verify(expected)
        for i, policy in enumerate(expected):
            with self.subTest(name=policy["metadata"]["name"], kind=policy["kind"]):
                self.assertRaises(ValueError, verify, expected[:i] + expected[i+1:])
                changed = deepcopy(expected)
                changed[i]["spec"].clear()
                self.assertRaises(ValueError, verify, changed)
                self.assertRaises(ValueError, verify, [*expected, policy])

    def test_only_exact_fixture_requests(self):
        for kind in ("Pod", "Job", "ConfigMap", "Secret"):
            outcomes = {c["allow"] for c in cases() if c["object"]["kind"] == kind}
            self.assertEqual(outcomes, {False, True})
        for item in policies():
            if item["kind"] != "ValidatingAdmissionPolicy":
                continue
            self.assertEqual(item["spec"]["failurePolicy"], "Fail")
            self.assertEqual(item["spec"]["matchConstraints"]["resourceRules"][0]["operations"], ["CREATE", "UPDATE"])
            self.assertIn("request.dryRun", item["spec"]["validations"][0]["expression"])

    def test_no_grants_while_an_installed_guard_is_stale(self):
        items = policies()
        validators = [entry for entry in items if entry["kind"] == "ValidatingAdmissionPolicy"]
        for entry in validators:
            entry["metadata"]["generation"] = 3
            entry["status"] = dict(observedGeneration=3)
        verify(items, installed=True)
        current = validators[0]
        for status in [dict(observedGeneration=2), dict(observedGeneration=3, typeChecking=dict(expressionWarnings=[{}]))]:
            current["status"] = status
            self.assertRaises(ValueError, verify, items, installed=True)
        current["status"] = dict(observedGeneration=3)
        current["metadata"]["deletionTimestamp"] = "2026-12-31T01:00:00Z"
        self.assertRaises(ValueError, verify, items, installed=True)

    def test_every_mutation_is_a_distinct_dry_run(self):
        requests = list(cases())
        unique = {json.dumps([case["user"], case["object"]], sort_keys=True) for case in requests}
        self.assertEqual(len(unique), len(requests))
        self.assertEqual(sum(c["allow"] for c in requests), 5)
        pod, = [p for p in policies() if p["kind"] == "ValidatingAdmissionPolicy" and
                p["metadata"]["name"].endswith("-pods")]
        rule, = pod["spec"]["matchConstraints"]["resourceRules"]
        self.assertIn("pods/ephemeralcontainers", rule["resources"])
        self.assertIn("dyn(object.spec)", pod["spec"]["validations"][-1]["expression"])
