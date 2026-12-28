import json
from pathlib import Path
import unittest


DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
EXAMPLE = DEPLOY / "examples/argocd"


class TeamAccessTest(unittest.TestCase):
    def test_core_has_no_server_or_example(self):
        for mode in ("local", "cluster"):
            overlay = (DEPLOY / "argocd" / mode / "kustomization.yaml").read_text()
            self.assertNotIn("examples", overlay)
            self.assertNotIn("argocd-server", overlay)
            resources = overlay.split("resources:\n")[1].split("patches:")[0]
            self.assertEqual(resources.strip().splitlines(), ["- namespace.yaml", "  - core-install.yaml"])

    def test_team_login(self):
        for stage in ("dev", "prod"):
            with self.subTest(stage=stage):
                patch = json.loads((EXAMPLE / stage / "argocd-cm.json").read_text())
                self.assertEqual(patch["metadata"]["name"], "argocd-cm")
                data = patch["data"]
                for setting in ("admin.enabled", "users.anonymous.enabled", "exec.enabled"):
                    self.assertEqual(data[setting], "false")
                self.assertEqual(data["url"], f"https://argocd.{stage}.invalid")
                provider = json.loads(data["oidc.config"])
                self.assertEqual(provider["issuer"], f"https://keycloak.{stage}.invalid/realms/staff")
                self.assertEqual(provider["clientID"], f"jaypay-argocd-{stage}")
                self.assertEqual(provider["clientSecret"], "$oidc.keycloak.clientSecret")
                self.assertIn("groups", provider["requestedScopes"])
                self.assertNotIn("insecureSkipVerify", provider)

    def test_server_stays_off(self):
        patch = json.loads((EXAMPLE / "server-patch.json").read_text())
        self.assertEqual(patch["metadata"]["name"], "argocd-server")
        self.assertEqual(patch["spec"]["replicas"], 0)
        spec = patch["spec"]["template"]["spec"]
        self.assertEqual(spec["serviceAccountName"], "argocd-server")
        self.assertFalse(spec["automountServiceAccountToken"])
        self.assertTrue(spec["securityContext"]["runAsNonRoot"])
        self.assertEqual(spec["securityContext"]["seccompProfile"]["type"], "RuntimeDefault")

    def test_only_named_readers_and_one_application(self):
        for stage in ("dev", "prod"):
            folder = EXAMPLE if stage == "dev" else EXAMPLE / stage
            groups = ["operators", "administrators"]
            if stage == "dev":
                groups.insert(0, "money-readers")
            policy = (folder / "argocd-rbac-cm.yaml").read_text().split("\ndata:\n", 1)[1]
            self.assertEqual(policy.splitlines(), [
                "  policy.default: role:authenticated",
                "  scopes: '[groups]'",
                "  policy.csv: |",
                f"    p, role:money-reader, applications, get, {stage}/{stage}-money-service, allow",
                *[f"    g, example:{group}, role:money-reader" for group in groups],
            ])
