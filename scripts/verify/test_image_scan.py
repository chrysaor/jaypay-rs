import contextlib
import datetime
import io
import json
import os
import subprocess
import tempfile
import unittest
from unittest import mock

import image_scan

DIGEST = "sha256:" + "a" * 64
TODAY = datetime.date(2026, 12, 7)


def exception(**fields):
    entry = {
        "image": "quay.io/keycloak/keycloak",
        "severity": "HIGH",
        "reason": "No release of Keycloak 26 ships a fixed sqlite-libs yet.",
        "issue": "https://github.com/chrysaor/jaypay-rs/issues/21",
        "expires": "2027-01-31",
        "findings": [{"id": "CVE-2026-0001", "package": "sqlite-libs"}],
    }
    entry.update(fields)
    return entry


def finding(identifier, package, severity, fixed="", published="2026-12-01T00:00:00Z"):
    return {"VulnerabilityID": identifier, "PkgName": package, "InstalledVersion": "1.0", "FixedVersion": fixed,
            "Severity": severity, "PublishedDate": published}


def report(*findings):
    return {"Results": [{"Target": "layer", "Vulnerabilities": list(findings)}, {"Target": "empty"}]}


class ThirdPartyImagesTest(unittest.TestCase):
    def test_the_list_holds_what_the_stacks_run_and_this_repository_does_not_build(self):
        services = {
            "postgres": {"image": f"postgres:18@{DIGEST}"},
            "keycloak": {"image": f"quay.io/keycloak/keycloak:26@{DIGEST}"},
            "otel-collector": {"build": {"context": "otel-collector"}},
            "grafana": {"image": "jaypay/grafana", "build": {"context": "grafana"}},
            "gateway-certificates": {"image": "jaypay/gateway"},
            "money-service": {"image": "jaypay/money-service", "pull_policy": "never"},
        }
        manifests = [
            {"kind": "StatefulSet", "spec": {"template": {"spec": {"containers": [
                {"image": f"postgres:18@{DIGEST}"},
                {"image": "localhost/jaypay-rs-grafana:working-tree"},
            ]}}}},
            {"kind": "Deployment", "spec": {"template": {"spec": {
                "initContainers": [{"image": f"valkey/valkey:8@{DIGEST}"}],
                "containers": [{"image": f"ghcr.io/chrysaor/jaypay-rs-money-service:0.14.0@{DIGEST}"}],
            }}}},
            {"kind": "ConfigMap", "data": {"settings": {"provider": {"image": "quay.io/argoproj/argocd:v3.5.9"}}}},
        ]
        dockerfiles = {"otel-collector": f"FROM busybox@{DIGEST} AS busybox\n\nFROM otel/collector:0.165.0@{DIGEST}\nCOPY a b\n"}

        images = image_scan.third_party(services, manifests, lambda build: dockerfiles[build["context"]], "ghcr.io/chrysaor")

        self.assertEqual(images, [
            f"otel/collector:0.165.0@{DIGEST}",
            f"postgres:18@{DIGEST}",
            "quay.io/argoproj/argocd:v3.5.9",
            f"quay.io/keycloak/keycloak:26@{DIGEST}",
            f"valkey/valkey:8@{DIGEST}",
        ])

    def test_a_compose_service_built_as_a_jaypay_image_runs_its_working_tree_image_on_the_cluster(self):
        self.assertEqual(image_scan.working_tree_image({"image": "jaypay/grafana", "build": {"context": "grafana"}}),
                         "localhost/jaypay-rs-grafana:working-tree")
        self.assertIsNone(image_scan.working_tree_image({"build": {"context": "otel-collector"}}))
        self.assertIsNone(image_scan.working_tree_image({"image": "jaypay/gateway"}))
        self.assertIsNone(image_scan.working_tree_image({"image": f"postgres:18@{DIGEST}"}))

    def test_the_repository_of_a_reference_drops_its_tag_and_digest(self):
        self.assertEqual(image_scan.repository(f"quay.io/keycloak/keycloak:26.8.2@{DIGEST}"), "quay.io/keycloak/keycloak")
        self.assertEqual(image_scan.repository("localhost:5000/team/tool:1"), "localhost:5000/team/tool")
        self.assertEqual(image_scan.repository("jaypay/grafana"), "jaypay/grafana")


class ExceptionsTest(unittest.TestCase):
    def read(self, *entries):
        return image_scan.read_exceptions(json.dumps({"exceptions": list(entries)}), TODAY)

    def test_a_complete_exception_is_read_per_finding(self):
        exceptions, problems = self.read(exception(findings=[
            {"id": "CVE-2026-0001", "package": "sqlite-libs"}, {"id": "CVE-2026-0002", "package": "guava"}]))
        self.assertEqual(problems, [])
        self.assertEqual([(e["image"], e["id"], e["package"], e["severity"], e["expired"]) for e in exceptions], [
            ("quay.io/keycloak/keycloak", "CVE-2026-0001", "sqlite-libs", "HIGH", False),
            ("quay.io/keycloak/keycloak", "CVE-2026-0002", "guava", "HIGH", False),
        ])

    def test_an_exception_without_a_reason_an_issue_an_expiry_or_findings_is_refused(self):
        for field in ("image", "severity", "reason", "issue", "expires", "findings"):
            entry = exception()
            del entry[field]
            _, problems = self.read(entry)
            self.assertEqual(len(problems), 1, field)
            self.assertIn(field, problems[0])
        _, problems = self.read(exception(findings=[]))
        self.assertEqual(len(problems), 1)
        _, problems = self.read(exception(findings=[{"id": "CVE-2026-0001"}]))
        self.assertEqual(len(problems), 1)

    def test_an_exception_of_a_critical_finding_lasts_at_most_30_days_and_of_a_high_one_90(self):
        _, problems = self.read(exception(severity="HIGH", expires="2027-03-08"))
        self.assertEqual(len(problems), 1)
        self.assertIn("lasts at most 90 days", problems[0])
        _, problems = self.read(exception(severity="HIGH", expires="2027-03-07"))
        self.assertEqual(problems, [])
        _, problems = self.read(exception(severity="CRITICAL", expires="2027-01-07"))
        self.assertEqual(len(problems), 1)
        self.assertIn("lasts at most 30 days", problems[0])
        _, problems = self.read(exception(severity="CRITICAL", expires="2027-01-06"))
        self.assertEqual(problems, [])

    def test_an_exception_names_a_repository_a_severity_a_date_and_an_issue_link(self):
        _, problems = self.read(
            exception(image=f"quay.io/keycloak/keycloak:26.8.2@{DIGEST}"),
            exception(severity="MEDIUM"),
            exception(expires="31.01.2027"),
            exception(issue="#21"),
            exception(extra="field"),
        )
        self.assertEqual(len(problems), 5, problems)

    def test_a_finding_listed_twice_is_refused(self):
        _, problems = self.read(exception(), exception(severity="CRITICAL", expires="2027-01-01"))
        self.assertEqual(len(problems), 1)
        self.assertIn("listed twice", problems[0])

    def test_the_check_fails_on_a_file_with_a_problem(self):
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "image-exceptions.json")
            with open(path, "w", encoding="utf-8") as handle:
                json.dump({"exceptions": [exception(expires="2099-01-01")]}, handle)
            output = io.StringIO()
            with contextlib.redirect_stdout(output), self.assertRaises(SystemExit) as raised:
                image_scan.main(["check", path])
            self.assertEqual(raised.exception.code, 1)
            self.assertIn("lasts at most 90 days", output.getvalue())

            with open(path, "w", encoding="utf-8") as handle:
                json.dump({"exceptions": [exception(expires="2026-12-31")]}, handle)
            with contextlib.redirect_stdout(io.StringIO()):
                image_scan.main(["check", path])

    def test_an_expired_exception_is_kept_and_marked(self):
        exceptions, problems = self.read(exception(expires="2026-12-06"))
        self.assertEqual(problems, [])
        self.assertTrue(exceptions[0]["expired"])


class EvaluateTest(unittest.TestCase):
    def exceptions(self, *entries):
        exceptions, problems = image_scan.read_exceptions(json.dumps({"exceptions": list(entries)}), TODAY)
        self.assertEqual(problems, [])
        return exceptions

    def evaluate(self, report, exceptions=(), image=f"quay.io/keycloak/keycloak:26@{DIGEST}"):
        return image_scan.evaluate(image, report, list(exceptions), TODAY)

    def test_a_high_or_critical_finding_with_a_fixed_version_and_no_exception_blocks(self):
        result = self.evaluate(report(finding("CVE-1", "guava", "HIGH", "33.0"), finding("CVE-2", "openssl", "CRITICAL", "3.5.10")))
        self.assertEqual([(f["id"], f["package"]) for f in result["blocked"]], [("CVE-1", "guava"), ("CVE-2", "openssl")])
        self.assertTrue(image_scan.fails([result]))

    def test_a_finding_without_a_fixed_version_is_listed_and_does_not_block(self):
        result = self.evaluate(report(finding("CVE-3", "java-21-openjdk-headless", "HIGH"), finding("CVE-4", "go-jose", "CRITICAL")))
        self.assertEqual(result["blocked"], [])
        self.assertEqual([(f["id"], f["package"], f["overdue"]) for f in result["unfixed"]],
                         [("CVE-3", "java-21-openjdk-headless", False), ("CVE-4", "go-jose", False)])
        self.assertFalse(image_scan.fails([result]))

    def test_a_finding_without_a_fix_shows_once_it_waits_longer_than_its_severity_allows(self):
        result = self.evaluate(report(
            finding("CVE-5", "a", "CRITICAL", published="2026-11-06T00:00:00Z"),
            finding("CVE-6", "b", "CRITICAL", published="2026-11-07T00:00:00Z"),
            finding("CVE-7", "c", "HIGH", published="2026-09-07T00:00:00Z"),
            finding("CVE-8", "d", "HIGH", published="2026-09-08T00:00:00Z"),
            finding("CVE-9", "e", "HIGH", published=""),
        ))
        self.assertEqual({f["id"]: f["overdue"] for f in result["unfixed"]},
                         {"CVE-5": True, "CVE-6": False, "CVE-7": True, "CVE-8": False, "CVE-9": False})
        self.assertFalse(image_scan.fails([result]))

    def test_a_finding_blocks_again_once_a_fix_appears(self):
        before = self.evaluate(report(finding("CVE-3", "guava", "HIGH")))
        after = self.evaluate(report(finding("CVE-3", "guava", "HIGH", "33.0")))
        self.assertFalse(image_scan.fails([before]))
        self.assertEqual([f["id"] for f in after["blocked"]], ["CVE-3"])

    def test_a_fixed_finding_with_an_exception_is_accepted_until_it_expires(self):
        result = self.evaluate(report(
            finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50"), finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50")),
            self.exceptions(exception()))
        self.assertEqual(result["blocked"], [])
        self.assertEqual([f["id"] for f in result["accepted"]], ["CVE-2026-0001"])
        self.assertFalse(image_scan.fails([result]))

        expired = self.evaluate(report(finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50")),
                                self.exceptions(exception(expires="2026-12-01")))
        self.assertEqual([f["id"] for f in expired["blocked"]], ["CVE-2026-0001"])
        self.assertIn("expired on 2026-12-01", expired["blocked"][0]["note"])
        self.assertTrue(image_scan.fails([expired]))

    def test_an_exception_of_a_high_finding_does_not_accept_it_once_it_is_critical(self):
        result = self.evaluate(report(finding("CVE-2026-0001", "sqlite-libs", "CRITICAL", "3.50")), self.exceptions(exception()))
        self.assertEqual([f["id"] for f in result["blocked"]], ["CVE-2026-0001"])
        self.assertIn("accepts HIGH", result["blocked"][0]["note"])

    def test_an_exception_holds_only_for_its_image_and_its_package(self):
        exceptions = self.exceptions(exception())
        other_image = self.evaluate(report(finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50")), exceptions, f"postgres:18@{DIGEST}")
        other_package = self.evaluate(report(
            finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50"), finding("CVE-2026-0001", "sqlite", "HIGH", "3.50")), exceptions)
        self.assertEqual(len(other_image["blocked"]), 1)
        self.assertEqual(other_image["unused"], [])
        self.assertEqual([f["package"] for f in other_package["blocked"]], ["sqlite"])

    def test_medium_and_low_findings_are_counted_and_do_not_block(self):
        result = self.evaluate(report(
            finding("CVE-1", "a", "MEDIUM", "2"), finding("CVE-2", "b", "LOW"), finding("CVE-3", "c", "LOW", "2"), finding("CVE-4", "d", "UNKNOWN")))
        self.assertEqual(result["blocked"], [])
        self.assertEqual(result["unfixed"], [])
        self.assertEqual(result["informed"], {"MEDIUM": 1, "LOW": 2, "UNKNOWN": 1})
        self.assertFalse(image_scan.fails([result]))

    def test_an_exception_that_matches_no_finding_that_blocks_fails_so_it_is_removed(self):
        exceptions = self.exceptions(exception())
        gone = self.evaluate(report(), exceptions)
        without_fix = self.evaluate(report(finding("CVE-2026-0001", "sqlite-libs", "HIGH")), exceptions)
        for result in (gone, without_fix):
            self.assertEqual([(e["id"], e["package"]) for e in result["unused"]], [("CVE-2026-0001", "sqlite-libs")])
            self.assertTrue(image_scan.fails([result]))

    def scan(self, main_file, release_file, reports):
        with tempfile.TemporaryDirectory() as folder:
            paths = {}
            for name, entries in (("main", main_file), ("release", release_file)):
                paths[name] = f"{folder}/{name}.json"
                with open(paths[name], "w", encoding="utf-8") as handle:
                    json.dump({"exceptions": entries}, handle)
            images = list(reports)
            with (mock.patch.object(image_scan, "trivy_report", lambda args, image: reports[image]),
                  mock.patch.object(image_scan, "today", lambda: TODAY),
                  mock.patch.dict("os.environ", {"GITHUB_STEP_SUMMARY": ""}),
                  mock.patch("builtins.print"),
                  self.assertRaises(SystemExit) as stopped):
                image_scan.main(["scan", "--trivy", "t", "--cache", "c", "--source", "remote", "--exceptions", paths["main"],
                                 "--released-exceptions", paths["release"], f"--released={images[1]}", images[0]])
        return stopped.exception.code

    def test_an_image_that_only_the_release_runs_is_judged_with_the_exceptions_of_that_release(self):
        found = report(finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50"))
        new, old = f"quay.io/keycloak/keycloak:27@{DIGEST}", f"quay.io/keycloak/keycloak:26@{DIGEST}"
        other = exception(findings=[{"id": "CVE-2026-0009", "package": "gone"}])

        self.assertEqual(self.scan([], [exception(), other], {new: report(), old: found}), 0)
        self.assertEqual(self.scan([exception()], [], {new: found, old: found}), 1)
        self.assertEqual(self.scan([exception()], [exception()], {new: report(), old: found}), 1)

    def test_a_released_image_is_judged_with_the_exceptions_of_the_image_as_it_is_built(self):
        exceptions = self.exceptions(exception(image="jaypay/grafana"))
        found = report(finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50"))
        released = "ghcr.io/chrysaor/jaypay-rs-grafana:0.18.0"
        named = image_scan.exception_image(released, "ghcr.io/chrysaor")
        self.assertEqual(named, "jaypay/grafana")
        self.assertEqual(image_scan.exception_image(f"postgres:18@{DIGEST}", "ghcr.io/chrysaor"), "postgres")
        self.assertEqual(image_scan.exception_image(released, None), "ghcr.io/chrysaor/jaypay-rs-grafana")
        accepted = image_scan.evaluate(released, found, exceptions, TODAY, named)
        self.assertEqual([f["id"] for f in accepted["accepted"]], ["CVE-2026-0001"])
        self.assertEqual(accepted["image"], released)
        self.assertEqual(len(image_scan.evaluate(released, found, exceptions, TODAY)["blocked"]), 1)

    def test_the_result_file_names_each_image_with_counts_and_no_finding(self):
        results = [
            self.evaluate(report(finding("CVE-1", "guava", "HIGH", "33.0"))),
            image_scan.evaluate(f"postgres:18@{DIGEST}", None, [], TODAY),
            self.evaluate(report()),
        ]
        self.assertEqual(image_scan.result_records(results), [
            {"image": f"quay.io/keycloak/keycloak:26@{DIGEST}", "blocked": 1, "unused": 0, "error": False},
            {"image": f"postgres:18@{DIGEST}", "blocked": 0, "unused": 0, "error": True},
            {"image": f"quay.io/keycloak/keycloak:26@{DIGEST}", "blocked": 0, "unused": 0, "error": False},
        ])

    def test_a_scan_that_did_not_run_fails(self):
        result = image_scan.evaluate(f"postgres:18@{DIGEST}", None, [], TODAY)
        self.assertTrue(result["error"])
        self.assertTrue(image_scan.fails([result]))

    def test_the_summary_lists_what_blocks_and_every_finding_without_a_fix(self):
        result = self.evaluate(report(
            finding("CVE-1", "guava", "HIGH", "33.0"),
            finding("CVE-3", "java-21-openjdk-headless", "HIGH", published="2026-01-01T00:00:00Z")))
        summary = image_scan.summary_markdown([result])
        self.assertIn("CVE-1 guava", summary)
        self.assertIn("CVE-3", summary)
        self.assertIn("java-21-openjdk-headless", summary)
        self.assertIn("past 90 days", summary)


class TrivyCommandTest(unittest.TestCase):
    def arguments(self, source, platform=None):
        return image_scan.argparse.Namespace(trivy="trivy@" + DIGEST, cache="cache", source=source, platform=platform)

    def image_report(self, image, **changes):
        return json.dumps(dict(SchemaVersion=2, ArtifactName=image, ArtifactType="container_image") | changes)

    def test_malformed_reports_are_failed_scans(self):
        image = "postgres:18"
        clean = self.image_report(image)
        duplicate = clean[:-1] + ', "Results": [{"Target":"os"}], "Results": []}'
        for raw in ("{}", "[]", '{"Results":', duplicate, self.image_report(image, ArtifactType="filesystem"),
                    self.image_report(image, Results={}), self.image_report(image, Results=[None]),
                    self.image_report(image, Results=[{"Target": "os", "Vulnerabilities": {}}]),
                    self.image_report(image, Results=[{"Target": "os", "Vulnerabilities": [None]}])):
            with self.subTest(raw=raw), mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, raw, "")):
                self.assertIsNone(image_scan.trivy_report(self.arguments("remote"), image))

    def test_a_failed_scan_does_not_erase_a_finding_or_stop_the_batch(self):
        images = ["quay.io/keycloak/keycloak:26", "broken:1", "missing:1", "offline:1", "empty:1"]
        found = self.image_report(images[0], **report(finding("CVE-2026-0001", "sqlite-libs", "HIGH", "3.50")))
        scans = [subprocess.CompletedProcess([], 0, found, ""),
                 subprocess.CompletedProcess([], 0, '{"Results":', ""),
                 FileNotFoundError("private-path"),
                 subprocess.CompletedProcess([], 1, "", "private-db-error"),
                 subprocess.CompletedProcess([], 0, self.image_report(images[-1]), "")]
        with tempfile.TemporaryDirectory() as folder:
            policy, output = f"{folder}/policy.json", f"{folder}/result.json"
            with open(policy, "w", encoding="utf-8") as handle:
                json.dump({"exceptions": [exception(expires=TODAY.isoformat())]}, handle)
            for days, blocked in ((0, 0), (1, 1)):
                log = io.StringIO()
                with (mock.patch("subprocess.run", side_effect=scans),
                      mock.patch.object(image_scan, "today", return_value=TODAY + datetime.timedelta(days=days)),
                      mock.patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": ""}),
                      contextlib.redirect_stdout(log), contextlib.redirect_stderr(log),
                      self.assertRaises(SystemExit) as stopped):
                    image_scan.main(["scan", "--trivy", "t", "--cache", "c", "--source", "remote",
                                     "--exceptions", policy, "--result", output, *images])
                self.assertEqual(stopped.exception.code, 1)
                self.assertNotIn("private-", log.getvalue())
                with open(output, encoding="utf-8") as handle:
                    records = json.load(handle)
                self.assertEqual([r["image"] for r in records], images)
                self.assertEqual([r["error"] for r in records], [False, True, True, True, False])
                self.assertEqual([r["blocked"] for r in records], [blocked, 0, 0, 0, 0])

    def test_reports_for_another_image_or_platform_and_unprintable_fields_fail(self):
        image = "postgres:18"
        args = self.arguments("remote", "linux/amd64")
        for raw, accepted in (
                (self.image_report("docker.io/library/postgres:18"), True),
                (self.image_report("other:18"), False),
                (self.image_report("postgres:17"), False),
                (self.image_report(image, Metadata={"ImageConfig": {"architecture": "arm64", "os": "linux"}}), False),
                (self.image_report(image, **report(finding("CVE-1", chr(0xD800), "HIGH", "2"))), False)):
            with self.subTest(raw=raw), mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, raw, "")):
                self.assertEqual(image_scan.trivy_report(args, image) is not None, accepted)

    def test_a_registry_scan_reads_the_platform_ci_runs_and_mounts_no_docker_socket(self):
        command = image_scan.trivy_command(self.arguments("remote", "linux/amd64"), f"postgres:18@{DIGEST}")
        self.assertIn("--platform", command)
        self.assertEqual(command[command.index("--platform") + 1], "linux/amd64")
        self.assertNotIn("/var/run/docker.sock:/var/run/docker.sock", command)
        self.assertEqual(command[-1], f"postgres:18@{DIGEST}")

    def test_a_docker_scan_reads_the_image_as_it_was_built(self):
        command = image_scan.trivy_command(self.arguments("docker"), "jaypay/grafana")
        self.assertNotIn("--platform", command)
        self.assertIn("/var/run/docker.sock:/var/run/docker.sock", command)


if __name__ == "__main__":
    unittest.main()
