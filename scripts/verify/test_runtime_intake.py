from copy import deepcopy
from datetime import timedelta
import unittest
import json


from runtime_intake import daily_snapshot, runtime_snapshot, target_key
from test_image_scan import exception
from test_runtime_inventory import AMD, ARM, OTHER, REPO, fixture, pod
from test_runtime_reports import FIXED, NOW, scan


class Intake(unittest.TestCase):
    def setUp(self):
        self.policy = json.dumps(dict(exceptions=[]))
        self.a, self.b = scan(AMD, "amd64"), scan(ARM, "arm64")
        self.a["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        self.data = dict(fixture(), reports=[self.a, self.b])
        self.targets = {(REPO, AMD, "linux/amd64"), (REPO, ARM, "linux/arm64")}

    def test_daily_coverage_uses_declared_targets(self):
        snapshot = daily_snapshot("test", fixture(), self.targets, [], NOW, self.policy)
        self.assertFalse(snapshot["covered"])
        self.assertEqual(len(snapshot["gaps"]), 2)

    def test_source_separation_and_duplicates(self):
        runtime = runtime_snapshot("test", self.data, NOW, self.policy)
        daily = daily_snapshot("test", fixture(), self.targets, [self.b, self.a, deepcopy(self.a)], NOW, self.policy)
        self.assertEqual(runtime["findings"], daily["findings"])
        self.assertEqual(len(runtime["findings"]), 1)
        self.assertEqual(runtime["gaps"], [])
        self.data["daily"] = []
        with self.assertRaises(ValueError):
            runtime_snapshot("test", self.data, NOW, self.policy)

    def test_expiry_and_unused_exceptions(self):
        text = json.dumps(dict(exceptions=[exception(image=REPO, expires=NOW.date().isoformat())]))
        self.assertEqual(runtime_snapshot("test", self.data, NOW, text)["findings"], [])
        later = NOW + timedelta(days=1)
        for record in self.data["reports"]:
            record["db"]["NextUpdate"] = (later + timedelta(hours=1)).isoformat()
        self.assertEqual(len(runtime_snapshot("test", self.data, later, text)["findings"]), 1)
        self.assertTrue(any("unused" in s for s in runtime_snapshot("test", self.data, later, text)["gaps"]))

    def test_inventory_is_independent_of_failed_target(self):
        self.b.update(exit_code=1, failure="database")
        extra = pod("new", OTHER)
        extra["spec"]["containers"][0]["image"] = REPO + "@" + OTHER
        self.data["pages"][0]["items"].append(extra)
        self.data["descriptors"].append(dict(name=REPO, digest=OTHER, platform="linux/arm64"))
        snapshot = runtime_snapshot("test", self.data, NOW, self.policy)
        self.assertEqual(snapshot["inventory"], [target_key((REPO, OTHER, "linux/arm64"))])
        self.assertEqual(len(snapshot["findings"]), 1)
        self.assertTrue(any("db_errors" in s and ARM in s for s in snapshot["gaps"]))
        self.data["history_complete"] = False
        denied = runtime_snapshot("test", self.data, NOW, self.policy)
        self.assertEqual(denied["inventory"], [])
        self.assertTrue(denied["gaps"])

    def test_replay_includes_unfixed_evidence_and_only_allowed_db_fields(self):
        self.a["db"]["extra"] = "not-for-storage"
        original = runtime_snapshot("test", self.data, NOW, self.policy)
        key = target_key((REPO, AMD, "linux/amd64"))
        self.assertNotIn("extra", original["metadata"][key]["db"])
        self.a["report"]["Results"][0]["Vulnerabilities"].append(
            dict(FIXED, VulnerabilityID="ADV-other", FixedVersion=""))
        changed = runtime_snapshot("test", self.data, NOW, self.policy)
        self.assertEqual(original["findings"], changed["findings"])
        self.assertNotEqual(original["metadata"], changed["metadata"])
        self.data["reports"].append(deepcopy(self.a))
        self.a["report"]["Results"][0]["Vulnerabilities"].reverse()
        self.assertEqual(changed, runtime_snapshot("test", self.data, NOW, self.policy))

    def test_bindings_match_across_sources_only_for_same_policy_and_day(self):
        daily = daily_snapshot("test", fixture(), self.targets, [self.a, self.b], NOW, self.policy)
        runtime = runtime_snapshot("test", self.data, NOW, self.policy)
        self.assertEqual(daily["binding"], runtime["binding"])
        self.assertNotEqual(daily["source"], runtime["source"])
        later = runtime_snapshot("test", self.data, NOW + timedelta(days=1), self.policy)
        self.assertNotEqual(daily["binding"], later["binding"])
