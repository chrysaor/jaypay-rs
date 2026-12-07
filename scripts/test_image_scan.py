import contextlib
import datetime
import io
import json
import os
import tempfile
import unittest

import image_scan

DIGEST = "sha256:" + "a" * 64
TODAY = datetime.date(2026, 12, 7)


def exception(**fields):
    entry = {
        "image": "quay.io/keycloak/keycloak",
        "id": "CVE-2026-0001",
        "package": "sqlite-libs",
        "reason": "No release of Keycloak ships a fixed sqlite-libs yet.",
        "issue": "https://github.com/chrysaor/jaypay-rs/issues/21",
        "expires": "2027-01-31",
    }
    entry.update(fields)
    return entry


def finding(identifier, package, severity, fixed=""):
    return {"VulnerabilityID": identifier, "PkgName": package, "InstalledVersion": "1.0", "FixedVersion": fixed, "Severity": severity}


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
    def test_a_complete_exception_is_read(self):
        exceptions, problems = image_scan.read_exceptions(json.dumps({"exceptions": [exception()]}), TODAY)
        self.assertEqual(problems, [])
        self.assertEqual([(e["image"], e["id"], e["package"], e["expired"]) for e in exceptions],
                         [("quay.io/keycloak/keycloak", "CVE-2026-0001", "sqlite-libs", False)])

    def test_an_exception_without_a_reason_an_issue_or_an_expiry_is_refused(self):
        for field in ("image", "id", "package", "reason", "issue", "expires"):
            entry = exception()
            del entry[field]
            _, problems = image_scan.read_exceptions(json.dumps({"exceptions": [entry]}), TODAY)
            self.assertEqual(len(problems), 1, field)
            self.assertIn(field, problems[0])

    def test_an_exception_that_lasts_longer_than_90_days_is_refused(self):
        _, problems = image_scan.read_exceptions(json.dumps({"exceptions": [exception(expires="2027-03-08")]}), TODAY)
        self.assertEqual(len(problems), 1)
        self.assertIn("at most 90 days", problems[0])
        _, problems = image_scan.read_exceptions(json.dumps({"exceptions": [exception(expires="2027-03-07")]}), TODAY)
        self.assertEqual(problems, [])

    def test_an_exception_names_a_repository_a_date_and_an_issue_link(self):
        entries = [
            exception(image=f"quay.io/keycloak/keycloak:26.8.2@{DIGEST}"),
            exception(expires="31.01.2027"),
            exception(issue="#21"),
            exception(extra="field"),
        ]
        _, problems = image_scan.read_exceptions(json.dumps({"exceptions": entries}), TODAY)
        self.assertEqual(len(problems), 4, problems)

    def test_the_check_fails_on_a_file_with_a_problem(self):
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "image-exceptions.json")
            with open(path, "w", encoding="utf-8") as handle:
                json.dump({"exceptions": [exception(expires="2099-01-01")]}, handle)
            output = io.StringIO()
            with contextlib.redirect_stdout(output), self.assertRaises(SystemExit) as raised:
                image_scan.main(["check", path])
            self.assertEqual(raised.exception.code, 1)
            self.assertIn("at most 90 days", output.getvalue())

            with open(path, "w", encoding="utf-8") as handle:
                json.dump({"exceptions": [exception(expires="2026-12-31")]}, handle)
            with contextlib.redirect_stdout(io.StringIO()):
                image_scan.main(["check", path])

    def test_an_expired_exception_is_kept_and_marked(self):
        exceptions, problems = image_scan.read_exceptions(json.dumps({"exceptions": [exception(expires="2026-12-06")]}), TODAY)
        self.assertEqual(problems, [])
        self.assertTrue(exceptions[0]["expired"])


class EvaluateTest(unittest.TestCase):
    def exceptions(self, *entries):
        exceptions, problems = image_scan.read_exceptions(json.dumps({"exceptions": list(entries)}), TODAY)
        self.assertEqual(problems, [])
        return exceptions

    def test_a_high_or_critical_finding_without_an_exception_blocks(self):
        result = image_scan.evaluate("quay.io/keycloak/keycloak:26@" + DIGEST, report(
            finding("CVE-1", "guava", "HIGH", "33.0"), finding("CVE-2", "openssl", "CRITICAL")), [])
        self.assertEqual([(f["id"], f["package"], f["fixed"]) for f in result["blocked"]], [("CVE-1", "guava", "33.0"), ("CVE-2", "openssl", "")])
        self.assertTrue(image_scan.fails([result]))

    def test_a_finding_with_an_exception_is_accepted_until_it_expires(self):
        result = image_scan.evaluate("quay.io/keycloak/keycloak:26@" + DIGEST, report(
            finding("CVE-2026-0001", "sqlite-libs", "HIGH"), finding("CVE-2026-0001", "sqlite-libs", "HIGH")), self.exceptions(exception()))
        self.assertEqual(result["blocked"], [])
        self.assertEqual([f["id"] for f in result["accepted"]], ["CVE-2026-0001"])
        self.assertFalse(image_scan.fails([result]))

        expired = image_scan.evaluate("quay.io/keycloak/keycloak:26@" + DIGEST, report(
            finding("CVE-2026-0001", "sqlite-libs", "HIGH")), self.exceptions(exception(expires="2026-12-01")))
        self.assertEqual([f["id"] for f in expired["blocked"]], ["CVE-2026-0001"])
        self.assertIn("expired on 2026-12-01", expired["blocked"][0]["note"])
        self.assertTrue(image_scan.fails([expired]))

    def test_an_exception_holds_only_for_its_image_and_its_package(self):
        exceptions = self.exceptions(exception())
        other_image = image_scan.evaluate(f"postgres:18@{DIGEST}", report(finding("CVE-2026-0001", "sqlite-libs", "HIGH")), exceptions)
        other_package = image_scan.evaluate(f"quay.io/keycloak/keycloak:26@{DIGEST}", report(
            finding("CVE-2026-0001", "sqlite-libs", "HIGH"), finding("CVE-2026-0001", "sqlite", "HIGH")), exceptions)
        self.assertEqual(len(other_image["blocked"]), 1)
        self.assertEqual(other_image["unused"], [])
        self.assertEqual([f["package"] for f in other_package["blocked"]], ["sqlite"])

    def test_medium_and_low_findings_are_counted_and_do_not_block(self):
        result = image_scan.evaluate(f"postgres:18@{DIGEST}", report(
            finding("CVE-1", "a", "MEDIUM"), finding("CVE-2", "b", "LOW"), finding("CVE-3", "c", "LOW"), finding("CVE-4", "d", "UNKNOWN")), [])
        self.assertEqual(result["blocked"], [])
        self.assertEqual(result["informed"], {"MEDIUM": 1, "LOW": 2, "UNKNOWN": 1})
        self.assertFalse(image_scan.fails([result]))

    def test_an_exception_of_the_scanned_image_that_matches_nothing_fails_so_it_is_removed(self):
        result = image_scan.evaluate(f"quay.io/keycloak/keycloak:26@{DIGEST}", report(), self.exceptions(exception()))
        self.assertEqual([(e["id"], e["package"]) for e in result["unused"]], [("CVE-2026-0001", "sqlite-libs")])
        self.assertTrue(image_scan.fails([result]))

    def test_a_scan_that_did_not_run_fails(self):
        result = image_scan.evaluate(f"postgres:18@{DIGEST}", None, [])
        self.assertTrue(result["error"])
        self.assertTrue(image_scan.fails([result]))


class TrivyCommandTest(unittest.TestCase):
    def arguments(self, source, platform=None):
        return image_scan.argparse.Namespace(trivy="trivy@" + DIGEST, cache="cache", source=source, platform=platform)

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
