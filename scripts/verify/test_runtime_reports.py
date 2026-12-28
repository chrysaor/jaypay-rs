import datetime
import json
import unittest
from copy import deepcopy

from runtime_reports import evaluate
from test_image_scan import exception, finding
from test_runtime_inventory import AMD, ARM, INDEX, REPO, fixture


NOW = datetime.datetime(2026, 12, 28, 0, 15, tzinfo=datetime.timezone.utc)
FIXED = finding("CVE-2026-0001", "sqlite-libs", "HIGH", "1.1")


def daily_finding():
    return dict(name=REPO, digest=AMD, platform="linux/amd64", error=False,
                blocked=[dict(id=FIXED["VulnerabilityID"], package=FIXED["PkgName"])])


def scan(child, arch):
    return dict(name=REPO, digest=child, platform="linux/" + arch, exit_code=0,
                db=dict(Version=2, UpdatedAt="2026-12-27T21:00:00Z", NextUpdate="2026-12-28T03:00:00Z"),
                report=dict(SchemaVersion=2, Trivy=dict(Version="0.76.2"), ArtifactType="container_image",
                            ArtifactName=REPO + "@" + child, CreatedAt="2026-12-27T23:55:00Z",
                            Metadata=dict(ImageConfig=dict(os="linux", architecture=arch)),
                            Results=[dict(Target="layer", Class="os-pkgs", Vulnerabilities=[])]))


class RuntimeReports(unittest.TestCase):
    def setUp(self):
        self.amd = scan(AMD, "amd64")
        self.arm = scan(ARM, "arm64")
        self.data = dict(fixture(), daily=[], reports=[self.amd, self.arm])

    def compare(self, *entries):
        return evaluate(self.data, NOW, json.dumps({"exceptions": entries}), "0.76.2")

    def test_two_platforms_and_three_replicas(self):
        result = self.compare()
        self.assertTrue(result["complete"])
        self.assertEqual(result["observations"], 3)
        self.assertEqual(result["scan_targets"], 2)
        self.assertEqual(result["blocked"], 0)
        self.assertEqual(result["scan_errors"], 0)

    def assert_gap(self):
        result = self.compare()
        self.assertFalse(result["complete"])
        self.assertGreater(result["scan_errors"], 0)

    def test_missing_report_does_not_erase_other_findings(self):
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        self.data["reports"].pop()
        result = self.compare()
        self.assertFalse(result["complete"])
        self.assertEqual(result["scan_errors"], 1)
        self.assertEqual(result["blocked"], 1)

    def test_scan_failure_even_with_a_previous_clean_report(self):
        for changes in (dict(exit_code=1), dict(exit_code=False), dict(report=None), dict(db=None)):
            with self.subTest(changes=changes):
                self.data["reports"][0] = dict(self.amd, **changes)
                self.assert_gap()

    def test_failed_scan_retry_cannot_disappear_behind_a_clean_result(self):
        self.data["reports"].append(dict(self.amd, exit_code=1))
        self.assert_gap()
        self.data["reports"].reverse()
        self.assert_gap()

    def test_database_must_be_current_at_scan_and_evaluation(self):
        for changes in (dict(Version=1), dict(NextUpdate=NOW.isoformat()), dict(UpdatedAt="2026-12-28T00:01:00Z"),
                        dict(NextUpdate="2026-12-28T03:00:00"), dict(UpdatedAt="unavailable")):
            with self.subTest(changes=changes):
                self.data["reports"][0] = dict(self.amd, db=dict(self.amd["db"], **changes))
                self.assert_gap()

    def test_wrong_target_version_time_or_non_vulnerability_scan(self):
        for changes in (dict(ArtifactName=REPO + "@" + INDEX), dict(ArtifactName="other/repo@" + AMD),
                        dict(Metadata=dict(ImageConfig=dict(os="linux", architecture="arm64"))),
                        dict(Metadata=dict(ImageConfig=dict(os="linux"))), dict(Trivy=dict(Version="0.0.1")),
                        dict(CreatedAt="2026-12-28T00:16:00Z"), dict(Results=[]),
                        dict(Results=[dict(Target="config", Class="config")])):
            with self.subTest(changes=changes):
                self.data["reports"][0] = dict(self.amd, report=dict(self.amd["report"], **changes))
                self.assert_gap()

    def test_repeated_report_and_daily_finding_count_once_for_each_platform(self):
        for record in self.data["reports"]:
            record["report"]["Results"][0]["Vulnerabilities"] = [FIXED, FIXED]
        self.data["reports"].append(deepcopy(self.amd))
        daily = daily_finding()
        self.data["daily"] = [daily, daily]
        result = self.compare()
        self.assertTrue(result["complete"])
        self.assertEqual(result["blocked"], 2)
        self.assertEqual(result["shared"], 1)
        self.assertEqual(result["runtime_only"], 1)
        self.assertNotIn(FIXED["VulnerabilityID"], json.dumps(result))

    def test_duplicate_severity_conflict_in_either_order_is_a_gap(self):
        low = dict(FIXED, Severity="LOW")
        for pair in ([low, FIXED], [FIXED, low]):
            self.amd["report"]["Results"][0]["Vulnerabilities"] = pair
            self.assert_gap()

    def test_exception_is_checked_on_evaluation_day_and_at_reported_severity(self):
        for record in self.data["reports"]:
            record["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        valid = exception(image=REPO, expires="2026-12-28")
        result = self.compare(valid)
        self.assertTrue(result["complete"])
        self.assertEqual(result["blocked"], 0)
        self.assertEqual(self.compare(dict(valid, expires="2026-12-27"))["blocked"], 2)
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [dict(FIXED, Severity="CRITICAL")]
        self.assertEqual(self.compare(valid)["blocked"], 1)

    def test_unused_exception_is_visible(self):
        result = self.compare(exception(image=REPO))
        self.assertGreater(result["unused"], 0)

    def test_unfixed_finding_survives_a_retry_without_blocking(self):
        self.arm["report"]["Results"][0]["Vulnerabilities"] = [dict(FIXED, FixedVersion="")]
        self.data["reports"].append(deepcopy(self.arm))
        result = self.compare()
        self.assertTrue(result["complete"])
        self.assertEqual(result["unfixed"], 1)
        self.assertEqual(result["blocked"], 0)

    def test_wrong_repository_digest_cannot_be_overridden_by_the_requested_name(self):
        metadata = self.amd["report"]["Metadata"]
        for values in ([REPO + "@" + ARM], [], ["invalid"], None):
            with self.subTest(values=values):
                metadata["RepoDigests"] = values
                self.assert_gap()
        metadata["RepoDigests"] = [REPO + "@" + AMD]
        self.assertTrue(self.compare()["complete"])

    def test_exception_aliases_cannot_give_docker_hub_a_jaypay_grant(self):
        for name, source, expected in (
                ("docker.io/library/postgres", "postgres", 0),
                ("ghcr.io/chrysaor/jaypay-rs-grafana", "jaypay/grafana", 0),
                ("jaypay/grafana", "jaypay/grafana", 2)):
            with self.subTest(name=name):
                data = json.loads(json.dumps(self.data).replace(REPO, name))
                for record in data["reports"]:
                    record["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
                policy = json.dumps({"exceptions": [exception(image=source, expires="2026-12-29")]})
                self.assertEqual(evaluate(data, NOW, policy, "0.76.2")["blocked"], expected)

    def test_malformed_daily_record_preserves_daily_and_shared_findings(self):
        daily = daily_finding()
        for records in ([{}, daily, daily], [daily, daily, {}]):
            self.data["daily"] = records
            for findings in ([], [FIXED]):
                with self.subTest(records=records, findings=findings):
                    self.amd["report"]["Results"][0]["Vulnerabilities"] = findings
                    result = self.compare()
                    self.assertFalse(result["complete"])
                    self.assertEqual(result["scan_errors"], 1)
                    self.assertEqual((result["blocked"], result["shared"], result["runtime_only"]),
                                     (1, len(findings), 0))

    def test_missing_or_non_list_source_preserves_the_other_source(self):
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        self.data["daily"] = [daily_finding()]
        for source in ("daily", "reports"):
            original = self.data.pop(source)
            for missing in (True, False):
                if not missing:
                    self.data[source] = {}
                with self.subTest(source=source, missing=missing):
                    result = self.compare()
                    self.assertFalse(result["complete"])
                    self.assertEqual(result["scan_errors"], 2 if source == "reports" else 1)
                    self.assertEqual(result["blocked"], 1)
            self.data[source] = original

    def test_malformed_daily_record_preserves_a_runtime_finding(self):
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        self.data["daily"] = [{}]
        self.assert_gap()
        self.assertEqual(self.compare()["blocked"], 1)

    def test_third_party_cannot_use_an_internal_exception(self):
        name = "ghcr.io/chrysaor/jaypay-rs-grafana"
        data = json.loads(json.dumps(self.data).replace(REPO, name))
        data["releases"][0]["images"][0].update(name=REPO)
        data["third_party"] = data["descriptors"]
        for pod in data["pages"][0]["items"]:
            pod["spec"]["containers"][0]["image"] = pod["status"]["containerStatuses"][0]["imageID"]
        for record in data["reports"]:
            record["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        policy = json.dumps({"exceptions": [exception(image="jaypay/grafana", expires="2026-12-29")]})
        result = evaluate(data, NOW, policy, "0.76.2")
        self.assertTrue(result["complete"])
        self.assertEqual(result["blocked"], 2)

    def test_ambiguous_release_gets_no_exception(self):
        old = deepcopy(self.data["releases"][0])
        old["version"] = "0.22.0"
        self.data["releases"].append(old)
        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        result = self.compare(exception(image=REPO, expires="2026-12-29"))
        self.assertFalse(result["complete"])
        self.assertEqual(result["blocked"], 1)

    def test_distinct_docker_hub_spellings_cannot_duplicate_an_exception(self):
        entries = [exception(image=name, expires="2026-12-29") for name in ("postgres", "docker.io/library/postgres")]
        self.assertFalse(self.compare(*entries)["complete"])

    def test_cli_keeps_private_data_out_of_errors_and_success(self):
        import io
        from unittest.mock import patch
        import runtime_reports

        self.amd["report"]["Results"][0]["Vulnerabilities"] = [FIXED]
        raw = json.dumps(self.data).encode()
        for value in (raw, b'{"reports":[], "reports":[]}', b'x' * (runtime_reports.LIMIT + 1)):
            with self.subTest(length=len(value)), patch.object(runtime_reports.sys, "argv", [
                    "runtime_reports.py", "aquasec/trivy:0.76.2@sha256:" + "a" * 64]), \
                    patch("sys.stdin", io.TextIOWrapper(io.BytesIO(value))), patch("sys.stdout", new_callable=io.StringIO) as out, \
                    patch("sys.stderr", new_callable=io.StringIO) as err, patch.object(runtime_reports, "datetime") as clock, \
                    patch.object(runtime_reports.Path, "read_text", return_value='{"exceptions":[]}'):
                clock.datetime.now.return_value = NOW
                clock.datetime.fromisoformat = datetime.datetime.fromisoformat
                self.assertEqual(runtime_reports.main(), 1)
                self.assertEqual(err.getvalue(), "")
                summary = json.loads(out.getvalue())
                self.assertTrue(all(type(v) in (int, bool) for v in summary.values()))
                if value == raw:
                    self.assertEqual(summary["blocked"], 1)
                else:
                    self.assertFalse(summary["complete"])
