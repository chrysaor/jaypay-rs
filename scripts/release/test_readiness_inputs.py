from pathlib import Path
import tempfile
import io
import tarfile
from unittest.mock import patch
import unittest

import dev_readiness


class ReadinessInputsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for name in ("dev/dependency.yaml", "dev/dependency/databases.yaml",
                     "dev/dependency/settlement-clickhouse.yaml", "dev/service.yaml", "dev/service/wallet-service.yaml",
                     "platform/dependency.yaml", "platform/network-policy.yaml",
                     "platform/dependency/prometheus.yaml", "platform/dependency/alertmanager.yaml",
                     "platform/network-policy/calls.yaml"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("{}")
        (self.root / "dev/service.yaml").write_text("env:\n  SERVICE_IDENTITY: proven\n")
        self.names = ["wallet-service"]

    def problems(self):
        return dev_readiness.problems(self.root, self.names)

    def test_reports_all_missing_inputs_without_printing_values(self):
        self.assertEqual([], self.problems())
        (self.root / "dev/service/wallet-service.yaml").unlink()
        (self.root / "dev/service.yaml").write_text("unrelated: private-setting")
        (self.root / "platform/dependency/alertmanager.yaml").unlink()
        for _ in range(2):
            report = " ".join(dev_readiness.problems(self.root, self.names, obsolete=True))
            for label in ("wallet-service", "SERVICE_IDENTITY", "alertmanager", "scrapeNamespaces"):
                self.assertIn(label, report)
            self.assertNotIn("private-setting", report)

    def test_missing_settlement_and_database_inputs_block_external_readiness(self):
        for item in ("databases", "settlement-clickhouse"):
            (self.root / f"dev/dependency/{item}.yaml").unlink()
            self.assertIn(f"missing dev/dependency/{item}.yaml", self.problems())

    def test_requires_policy_inputs(self):
        (self.root / "platform/network-policy/calls.yaml").unlink()
        self.assertIn("network-policy", " ".join(self.problems()))

    def test_rejects_an_unexpected_service(self):
        (self.root / "dev/service/other-service.yaml").touch()
        self.assertTrue(self.problems())

    def test_missing_candidate_environment_contract_fails(self):
        with self.assertRaisesRegex(ValueError, "clusterEnvironment"):
            dev_readiness.check_schema({"properties": {}})
        with self.assertRaisesRegex(ValueError, "clusterEnvironment"):
            dev_readiness.check_schema({"properties": {"clusterEnvironment": {"enum": ["prod"]}}})
        dev_readiness.check_schema({"properties": {"clusterEnvironment": {"enum": ["dev"]}}})

    def test_unrelated_platform_values_are_scanned_but_never_mounted(self):
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w") as archive:
            body = b"scrapeNamespaces: []"
            member = tarfile.TarInfo("platform/dependency/grafana.yaml")
            member.size = len(body)
            archive.addfile(member, io.BytesIO(body))
        with patch("dev_readiness.git", return_value=payload.getvalue()):
            self.assertTrue(dev_readiness.stage(".", "revision", self.root, ["platform"]))
        self.assertFalse((self.root / "platform/dependency/grafana.yaml").exists())

    def test_missing_or_misdirected_chart_links_are_not_reconstructed(self):
        for target in (None, "../../../../infra/docker/other"):
            payload = io.BytesIO()
            with tarfile.open(fileobj=payload, mode="w") as archive:
                if target:
                    member = tarfile.TarInfo("deploy/charts/dependency/files/prometheus")
                    member.type = tarfile.SYMTYPE
                    member.linkname = target
                    archive.addfile(member)
            with patch("dev_readiness.git", return_value=payload.getvalue()), self.assertRaisesRegex(ValueError, "link"):
                dev_readiness.stage(".", "candidate", self.root, ["deploy"], candidate=True)
