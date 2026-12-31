import unittest
from datetime import datetime, timedelta, timezone
from unittest.mock import patch

from runtime_plan import exercise, fixture, work_key, validate_result
from runtime_inventory import INVALID
from test_runtime_inventory import ARM, AMD, REPO
from test_runtime_reports import FIXED, scan


NOW = datetime(2026, 12, 28, 1, tzinfo=timezone.utc)


def request(source):
    return fixture(dict(epoch=1, scope="cluster-id/namespace-id", batch="one",
                starts="2026-12-28T00:00:00Z", deadline="2026-12-28T02:00:00Z",
                repo=REPO, child=ARM, config=AMD, platform="linux/arm64", variant="v8",
                scanner="sha256:" + "e" * 64, profile="sha256:" + "a" * 64, database="sha256:" + "f" * 64,
                db=scan(ARM, "arm64")["db"]), source)


def report_for(plan, attempt):
    report = scan(plan["child"], plan["platform"].split("/")[1])["report"]
    report["CreatedAt"] = NOW.isoformat()
    report["Metadata"].update(ImageID=plan["config"], RepoDigests=[report["ArtifactName"]])
    report["Results"][0]["Vulnerabilities"] = [FIXED]
    return report


class PlanTests(unittest.TestCase):
    def setUp(self):
        self.daily = request("daily")
        self.runtime = request("runtime")
        self.report = report_for(self.daily, None)

    def test_proof_is_source_specific_but_work_is_shared(self):
        self.assertEqual(work_key(self.daily, NOW), work_key(self.runtime, NOW))
        for field in ("config", "child", "scanner", "database", "profile"):
            other = dict(self.runtime, **{field: "sha256:" + "8" * 64})
            self.assertNotEqual(work_key(self.daily, NOW), work_key(other, NOW))
        for change in (dict(epoch=2), dict(scope="replacement"), dict(batch="retry"),
                       dict(repo="registry.example.org/another"), dict(platform="linux/amd64", variant="")):
            self.assertNotEqual(work_key(self.daily, NOW), work_key(dict(self.runtime, **change), NOW))

    def test_unknown_scope_or_stale_evidence_stops_before_launch(self):
        with patch("runtime_plan.postgres", side_effect=AssertionError):
            for change in (dict(epoch=True), dict(scope=""), dict(proof=self.daily["proof"]),
                           dict(starts="2026-12-27T23:59:59Z"), dict(epoch=2), dict(batch="retry"),
                           dict(database="tag"), dict(variant="v7"), dict(proof=""),
                           dict(deadline=NOW.isoformat()), dict(db=dict(self.runtime["db"], NextUpdate=NOW.isoformat()))):
                with self.subTest(change=change), self.assertRaises(INVALID):
                    exercise(self.daily, dict(self.runtime, **change), report_for, lambda: NOW)

    def test_result_must_match_scope_and_time_at_reuse(self):
        validate_result(self.daily, self.report, NOW)
        for record in (dict(self.report, ArtifactName="wrong"),
                       dict(self.report, CreatedAt="2026-12-27T23:59:00Z"),
                       dict(self.report, CreatedAt="2026-12-28T01:00:01Z"),
                       dict(self.report, Metadata=dict(self.report["Metadata"], ImageID=ARM)),
                       dict(self.report, Results=[]), dict(blocked=0)):
            with self.assertRaises(INVALID):
                validate_result(self.daily, record, NOW)
        with self.assertRaises(INVALID):
            validate_result(self.daily, self.report, NOW + timedelta(hours=1))

    def test_reject_summary_wrong_variant_or_extra_digests(self):
        for changed in (dict(RepoDigests=[self.report["ArtifactName"], REPO + "@" + AMD]),
                        dict(ImageConfig=dict(os="linux", architecture="arm64", variant="v7"))):
            with self.assertRaises(INVALID):
                validate_result(self.daily, dict(self.report, Metadata=dict(self.report["Metadata"], **changed)), NOW)

    def test_database_must_be_available_at_scan_time(self):
        plan = dict(self.daily, db=dict(self.daily["db"], DownloadedAt="2026-12-28T00:59:59Z"))
        report = dict(self.report, CreatedAt="2026-12-28T00:30:00Z")
        with self.assertRaises(ValueError):
            validate_result(plan, report, NOW)

    def test_revoked_or_incomplete_sources_cannot_claim_work(self):
        from runtime_plan import plan_keys
        self.assertIsInstance(self.runtime["proof"], dict)
        for changes in (dict(granted=False), dict(history_complete=False), dict(provenance=False),
                        dict(catalog_complete=False), dict(scope="other"), dict(container="")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                plan_keys(dict(daily=self.daily, runtime=dict(self.runtime, proof=dict(self.runtime["proof"], **changes))), NOW)

    def test_lock_wait_cannot_reuse_expired_database(self):
        import json
        from runtime_plan import Work
        requests = dict(daily=self.daily, runtime=self.runtime)
        clock = [NOW]

        def query(sql):
            if "FROM slot" in sql:
                return json.dumps(requests)
            clock[0] += timedelta(hours=1)
            return json.dumps({work_key(self.daily, NOW): ["attempt", self.report]})

        worker = Work(query, NOW)
        with self.assertRaises(ValueError):
            worker.read(requests, lambda: clock[0])

    def test_day_change_requires_another_plan(self):
        plan = dict(self.daily, deadline="2026-12-30T00:00:00Z",
                    db=dict(self.daily["db"], NextUpdate="2026-12-30T00:00:00Z"))
        with self.assertRaises(ValueError):
            validate_result(plan, self.report, NOW + timedelta(days=1))
