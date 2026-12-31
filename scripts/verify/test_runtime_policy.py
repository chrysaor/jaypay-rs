from copy import deepcopy
from datetime import timedelta
import json
import unittest

from image_scan import findings
from runtime_intake import revision
from runtime_multi import check_report, plan_target
from runtime_policy import evaluate
from runtime_shared import options
from test_image_scan import exception
from test_runtime_multi import sample


class Policy(unittest.TestCase):
    def setUp(self):
        self.plans, self.reports, self.receipts, self.now = sample()[6:]
        self.day = self.now.date()
        self.entry = exception(image=self.plans["A"]["repo"], expires=self.day.isoformat())
        self.targets = {key: plan_target(plan) for key, plan in self.plans.items()}

    def parts(self):
        parts = []
        for name, report in self.reports.items():
            source, key = name.split(":")
            plan = self.plans[key]
            receipt = dict(self.receipts[name], inputs=revision(plan), report=revision(report))
            verified = check_report(plan, source, report, receipt, self.now)
            self.assertCountEqual(verified["raw"], findings(report))
            evidence = dict(verified, receipt=receipt)
            parts.append(dict(source=source, target=plan_target(plan), evidence=evidence))
        return parts

    def rows(self, *keys):
        return sorted([self.targets[key], "CVE-2026-0001", "sqlite-libs"] for key in keys)

    def decide(self, *entries):
        return evaluate(self.parts(), json.dumps(dict(exceptions=entries)), self.day)

    def test_expiry_is_inclusive_and_replay_does_not_mutate_evidence(self):
        parts = self.parts()
        baseline = deepcopy(parts)
        text = json.dumps(dict(exceptions=[self.entry]))
        active = evaluate(parts, text, self.day)
        self.assertEqual(active["accepted"], self.rows("A", "B"))
        self.assertEqual(active["blocked"], [])
        self.assertEqual(active["unused"], self.rows("C"))
        self.assertEqual(active["zero"], [self.targets["C"]])
        expired = evaluate(parts, text, self.day + timedelta(days=1))
        self.assertEqual(expired["blocked"], self.rows("A", "B"))
        self.assertEqual(expired["accepted"], [])
        self.assertEqual(parts, baseline)

    def test_unrelated_exception_is_neither_applied_nor_unused(self):
        result = self.decide(exception())
        self.assertEqual(result["blocked"], self.rows("A", "B"))
        self.assertEqual(result["unused"], [])
        self.assertEqual(result["accepted"], [])

    def test_severity_increase_overrides_acceptance(self):
        self.reports["daily:B"]["Results"][0]["Vulnerabilities"][0]["Severity"] = "CRITICAL"
        result = self.decide(self.entry)
        self.assertEqual(result["accepted"], self.rows("A"))
        self.assertEqual(result["blocked"], self.rows("B"))

    def test_unfixed_and_informational_are_not_raw_zero(self):
        for name in ("daily:A", "runtime:A"):
            del self.reports[name]["Results"][0]["Vulnerabilities"][0]["FixedVersion"]
        self.reports["daily:B"]["Results"][0]["Vulnerabilities"][0]["Severity"] = "LOW"
        result = self.decide(self.entry)
        self.assertEqual(result["unfixed"], self.rows("A"))
        self.assertEqual(result["informed"], self.rows("B"))
        self.assertEqual(result["unused"], self.rows("A", "B", "C"))
        self.assertEqual(result["zero"], [self.targets["C"]])
        self.assertEqual(result["blocked"], [])
        for name in ("daily:A", "runtime:A"):
            self.reports[name]["Results"][0]["Vulnerabilities"][0]["FixedVersion"] = "2.0"
        self.assertEqual(self.decide()["blocked"], self.rows("A"))

    def test_third_party_cannot_borrow_release_alias(self):
        plan = self.plans["B"]
        plan["repo"] = "ghcr.io/chrysaor/jaypay-rs-wallet-service"
        image = plan["repo"] + "@" + plan["child"]
        plan["profile"] = "sha256:" + revision(options("os")[:-1] + [image])
        self.targets["B"] = plan_target(plan)
        report = self.reports["daily:B"]
        report["ArtifactName"] = image
        report["Metadata"]["RepoDigests"] = [image]
        result = self.decide(exception(image="jaypay/wallet-service"))
        self.assertEqual(result["accepted"], [])
        self.assertEqual(result["blocked"], self.rows("A", "B"))

    def test_reject_forged_raw_severity_and_evidence_revision(self):
        for tamper in ("severity", "revision", "omission"):
            parts = self.parts()
            evidence = parts[0]["evidence"]
            if tamper == "severity":
                evidence["raw"][0]["severity"] = "LOW"
            elif tamper == "revision":
                evidence["metadata"]["evidence"] = revision([])
            else:
                del evidence["raw"]
            with self.subTest(tamper=tamper), self.assertRaises(ValueError):
                evaluate(parts, '{"exceptions":[]}', self.day)

    def test_reject_duplicate_policy_and_disagreement_before_suppression(self):
        with self.assertRaises(ValueError):
            self.decide(self.entry, self.entry)
        self.reports["runtime:A"]["Results"][0]["Vulnerabilities"][0]["FixedVersion"] = "2.0"
        with self.assertRaises(ValueError):
            self.decide(self.entry)

    def test_source_binding_and_proof_before_evaluation(self):
        for tamper in ("duplicate", "receipt"):
            parts = self.parts()
            if tamper == "duplicate":
                parts.append(deepcopy(parts[0]))
            else:
                parts[0]["evidence"]["receipt"]["source"] = "runtime"
            with self.subTest(tamper=tamper), self.assertRaises(ValueError):
                evaluate(parts, '{"exceptions":[]}', self.day)

    def test_docker_hub_policy_aliases_resolve_once(self):
        alias = dict(self.entry, image="alpine")
        self.assertEqual(self.decide(alias)["accepted"], self.rows("A", "B"))
        with self.assertRaises(ValueError):
            self.decide(alias, self.entry)
