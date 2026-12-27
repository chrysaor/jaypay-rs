import unittest
from copy import deepcopy

from runtime_inventory import evaluate
from test_runtime_inventory import AMD, ARM, INDEX, OTHER, REPO, fixture, running


PROVENANCE = "https://slsa.dev/provenance/v1"
SBOMS = ("https://cyclonedx.org/bom", "https://spdx.dev/Document/v2.3")


def evidence_fixture():
    data = fixture()
    checks = [(INDEX, PROVENANCE)] + [(child, predicate) for child in (AMD, ARM) for predicate in SBOMS]
    data["attestations"] = [dict(version=data["approved"], name=REPO, digest=digest, predicate=predicate)
                            for digest, predicate in checks]
    return data


class RuntimeEvidence(unittest.TestCase):
    def test_inventory_cannot_silently_ignore_attestations(self):
        self.assertFalse(evaluate(evidence_fixture())["complete"])

    def test_each_check_is_required_once_across_replicas_and_platforms(self):
        data = evidence_fixture()
        checks = data["attestations"]
        for index, row in enumerate(checks):
            with self.subTest(row=row):
                partial = checks[:index] + checks[index + 1:]
                result = evaluate(data | dict(attestations=partial * 2), evidence=True)
                self.assertFalse(result["complete"])
                self.assertEqual(result["missing_attestations"], 1)
        result = evaluate(data | dict(attestations=[]), evidence=True)
        self.assertFalse(result["complete"])
        self.assertEqual(result["missing_attestations"], 5)

    def test_retries_are_idempotent_and_only_counts_leave_the_rehearsal(self):
        data = evidence_fixture()
        original = deepcopy(data)
        result = evaluate(data, evidence=True)
        self.assertEqual(data, original)
        self.assertTrue(result["complete"])
        self.assertEqual((result["observations"], result["scan_targets"], result["missing_attestations"]), (3, 2, 0))
        for private in (REPO, INDEX, AMD, ARM, PROVENANCE, *SBOMS, "pod-a", data["approved"]):
            self.assertNotIn(private, str(result))
        data["attestations"] = list(reversed(data["attestations"])) * 2
        self.assertEqual(evaluate(data, evidence=True), result)

    def test_other_versions_repositories_and_subjects_never_substitute(self):
        for index, digest in ((0, AMD), (1, INDEX), (3, AMD)):
            for change in (dict(version="0.22.0"), dict(name=REPO + "-copy"), dict(digest=digest)):
                with self.subTest(index=index, change=change):
                    data = evidence_fixture()
                    data["attestations"][index].update(change)
                    self.assertFalse(evaluate(data, evidence=True)["complete"])

    def test_unused_platform_and_third_party_need_no_attestations(self):
        data = evidence_fixture()
        data["attestations"] = [row for row in data["attestations"] if row["digest"] != ARM]
        repo = "registry.example.test/team/sidecar"
        descriptor = dict(name=repo, digest=OTHER, platform="linux/arm64")
        data["third_party"].append(descriptor)
        data["descriptors"].append(descriptor)
        item = data["pages"][0]["items"][-1]
        item["spec"]["containers"] = [dict(name="sidecar", image=repo + "@" + OTHER)]
        item["status"]["containerStatuses"] = [running("sidecar", repo, OTHER)]
        result = evaluate(data, evidence=True)
        self.assertTrue(result["complete"])
        self.assertEqual((result["scan_targets"], result["missing_attestations"]), (2, 0))

    def test_shared_child_cannot_select_a_release_even_with_all_checks(self):
        data = evidence_fixture()
        old = deepcopy(data["releases"][0])
        old["version"] = "0.22.0"
        data["releases"].append(old)
        data["attestations"] += [row | dict(version=old["version"]) for row in data["attestations"]]
        result = evaluate(data, evidence=True)
        self.assertFalse(result["complete"])
        self.assertEqual(result["ambiguous"], 3)
        data["releases"].reverse()
        self.assertEqual(evaluate(data, evidence=True), result)

    def test_unlisted_child_cannot_be_covered_by_the_known_targets(self):
        data = evidence_fixture()
        item = data["pages"][0]["items"][-1]
        item["spec"]["containers"][0]["image"] = REPO + "@" + OTHER
        item["status"]["containerStatuses"][0]["imageID"] = REPO + "@" + OTHER
        data["descriptors"].append(dict(name=REPO, digest=OTHER, platform="linux/arm64"))
        data["attestations"] = [row for row in data["attestations"] if row["digest"] != ARM]
        result = evaluate(data, evidence=True)
        self.assertFalse(result["complete"])
        self.assertEqual(result["unlisted"], 1)

    def test_malformed_extra_rows_fail_even_if_all_checks_are_present(self):
        data = evidence_fixture()
        checks = data["attestations"]
        row = checks[0]
        for bad in (None, {}, [], row | dict(extra=True), row | dict(version="latest"),
                    row | dict(name=""), row | dict(digest="latest"), row | dict(predicate=[]),
                    row | dict(predicate="unknown")):
            with self.subTest(bad=bad):
                self.assertFalse(evaluate(data | dict(attestations=checks + [bad]), evidence=True)["complete"])
        self.assertFalse(evaluate(fixture(), evidence=True)["complete"])
        for bad in (None, {}, "invalid"):
            with self.subTest(bad=bad):
                self.assertFalse(evaluate(data | dict(attestations=bad), evidence=True)["complete"])

    def test_notices_and_evidence_are_separate_modes(self):
        data = evidence_fixture()
        data.update(daily=[], runtime=[entry | dict(blocked=[], error=False) for entry in data["descriptors"]])
        self.assertFalse(evaluate(data, notices=True)["complete"])
        self.assertFalse(evaluate(data, evidence=True)["complete"])

    def test_a_complete_set_of_checks_cannot_repair_incomplete_inventory(self):
        data = evidence_fixture()
        data["history_complete"] = False
        self.assertFalse(evaluate(data, evidence=True)["complete"])
        data["history_complete"] = True
        data["descriptors"].pop()
        self.assertFalse(evaluate(data, evidence=True)["complete"])
