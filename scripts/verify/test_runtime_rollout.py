import unittest
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from io import StringIO

from runtime_rollout import compare, measure
from test_runtime_inventory import OTHER, REPO, fixture


class RuntimeRollout(unittest.TestCase):
    def test_two_snapshots_cover_three_targets_and_miss_one_short_job(self):
        result = measure()
        self.assertIs(result["complete"], True)
        self.assertEqual(result["snapshots"], 2)
        self.assertEqual(result["observations"], 6)
        self.assertEqual(result["targets"], 3)
        self.assertEqual(result["missed_targets"], 1)
        self.assertEqual(result["unlisted"], 1)
        self.assertEqual(result["unexpected"], 1)
        self.assertGreater(result["bytes"], 0)
        self.assertTrue(all(type(value) in (int, bool, float) for value in result.values()))

    def test_partial_missing_or_replayed_snapshot_cannot_borrow_the_first_sample(self):
        first = fixture()
        for case in ("partial", "missing", "replayed"):
            with self.subTest(case=case):
                second = deepcopy(first)
                page = second["pages"][0]
                if case == "partial":
                    page["metadata"].update({"resourceVersion": "2", "continue": "next"})
                elif case == "missing":
                    second["pages"].clear()
                result = compare(first, second)
                self.assertIs(result["complete"], False)
                self.assertEqual(result["snapshots"], 1)
                self.assertEqual(result["observations"], 3)
                self.assertEqual(result["targets"], 2)

    def test_distinct_versions_with_identical_pods_count_both_without_exporting_the_inventory(self):
        first = fixture()
        first["pages"][0]["items"][0]["metadata"]["uid"] = "internal-pod-identity"
        second = deepcopy(first)
        second["pages"][0]["metadata"]["resourceVersion"] = "new-version"
        original = deepcopy((first, second))
        output = StringIO()
        with redirect_stdout(output), redirect_stderr(output):
            result = compare(first, second)
        self.assertIs(result["complete"], True)
        self.assertEqual(result["observations"], 6)
        self.assertEqual(result["targets"], 2)
        self.assertEqual((first, second), original)
        self.assertTrue(all(type(value) in (int, bool, float) for value in result.values()))
        self.assertEqual(output.getvalue(), "")

    def test_unlisted_child_is_visible_after_a_restart_or_a_replacement_with_the_same_name(self):
        first = fixture()
        first["pages"][0]["items"][-1]["metadata"]["name"] = "payments"
        first["descriptors"].append(dict(name=REPO, digest=OTHER, platform="linux/arm64"))
        for replaced in (True, False):
            with self.subTest(replaced=replaced):
                second = deepcopy(first)
                page = second["pages"][0]
                page["metadata"]["resourceVersion"] = "2"
                item = page["items"][-1]
                if replaced:
                    item["metadata"]["uid"] = "replacement"
                item["spec"]["containers"][0]["image"] = REPO + "@" + OTHER
                item["status"]["containerStatuses"][0]["imageID"] = REPO + "@" + OTHER
                result = compare(first, second)
                self.assertEqual(result["observations"], 6)
                self.assertEqual(result["unlisted"], 1)

    def test_between_sample_does_not_create_a_miss_for_an_already_seen_target(self):
        first = fixture()
        second = deepcopy(first)
        second["pages"][0]["metadata"]["resourceVersion"] = "3"
        between = deepcopy(first)
        between["pages"][0]["metadata"]["resourceVersion"] = "2"
        result = compare(first, second, between=between)
        self.assertEqual(result["missed_targets"], 0)
        self.assertEqual(result["observations"], 6)
        self.assertEqual(result["bytes"], compare(first, second)["bytes"])
