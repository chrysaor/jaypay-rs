import unittest

from runtime_intake import revision, target_key
from runtime_release import bound
from runtime_release_fixture import approved_proof


class ReleaseProof(unittest.TestCase):
    def setUp(self):
        self.repo = "ghcr.io/chrysaor/jaypay-rs-payment-service"
        self.child = "sha256:" + revision("child")
        self.target = target_key((self.repo, self.child, "linux/arm64"))
        self.evidence = revision([])

    def test_keeps_source_and_scan_identity_for_each_platform(self):
        for platform in ("linux/arm64", "linux/amd64"):
            target = target_key((self.repo, self.child, platform))
            result = approved_proof(target, self.evidence)
            self.assertEqual(result["target"], target)
            self.assertEqual(result["evidence"], self.evidence)
            self.assertEqual(result["source"], "chrysaor/jaypay-rs")
            self.assertEqual(result["version"], "0.23.0")
            self.assertNotEqual(result["index"], self.child)
            self.assertEqual(len(result["predicates"]), 3)
            self.assertEqual(approved_proof(target, self.evidence), result)

    def test_matching_tuples_cannot_substitute_for_approval_and_verified_subjects(self):
        for fault in ("legacy", "commit", "bytes", "ambiguous", "source", "missing", "provenance",
                      "duplicate", "platform", "index", "truncated", "repository", "spdx"):
            with self.subTest(fault=fault):
                self.assertIsNone(approved_proof(self.target, self.evidence, fault))

    def test_only_the_exact_registry_and_an_evidence_revision_can_bind_a_target(self):
        alias = self.target.replace("ghcr.io", "ghcr.io.invalid")
        self.assertIsNone(approved_proof(alias, self.evidence))
        self.assertIsNone(approved_proof(self.target, ""))


    def test_fresh_receipt_must_bind_every_field_to_the_same_target_and_report(self):
        proof = approved_proof(self.target, self.evidence)
        self.assertTrue(bound(proof, self.target, self.evidence))
        for key in proof:
            incomplete = proof.copy()
            del incomplete[key]
            with self.subTest(key=key):
                self.assertFalse(bound(incomplete, self.target, self.evidence))
        self.assertFalse(bound(proof, self.target, revision("new")))
        self.assertFalse(bound(proof, self.target.replace("arm64", "amd64"), self.evidence))
