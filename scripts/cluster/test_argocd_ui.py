import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = r"""#!/bin/sh
set -eu
printf '%s %s\n' "${0##*/}" "$*" >> calls
test -z "${ARGOCD_OPTS:-}${ARGOCD_SERVER:-}${HTTPS_PROXY:-}${KUBERNETES_MASTER:-}"
test "${KUBECONFIG:-}" != /other
case "$*" in
  *"config view"*) cat config ;;
  *"get applicationsets.argoproj.io"*)
    if test -f forbidden; then echo private-error >&2; exit 1; fi
    cat sets ;;
  *"get namespace"*) cat namespaces ;;
  *"get applications.argoproj.io"*) cat apps ;;
  *"version"*) cat version ;;
  *"admin dashboard"*)
    touch started
    printf '%s\n' "$HOME" > home
    if test -f interrupt; then kill -INT "$PPID"; exit 130; fi
    if test -f busy; then exit 1; fi ;;
  *) exit 1 ;;
esac
"""


class DashboardTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for executable in ("kubectl", "argocd"):
            command = self.root / executable
            command.write_text(COMMAND)
            command.chmod(0o700)
        pin = self.root / "scripts/verify/verify.sh"
        pin.parent.mkdir(parents=True)
        pin.write_text("ARGOCD_VERSION=v3.6.7\n")
        (self.root / "version").write_text("argocd: v3.6.7\n")
        self.file = self.root / "build/k8s/kubeconfig"
        self.file.parent.mkdir(parents=True)
        self.file.write_text("local")
        name = "kind-jaypay"
        data = os.urandom(8).hex()
        self.cluster = {"server": "https://127.0.0.1:60123", "certificate-authority-data": data}
        self.user = {"client-certificate-data": data, "client-key-data": data}
        self.config = {
            "current-context": name,
            "contexts": [{"name": name, "context": {"cluster": name, "user": name}}],
            "clusters": [{"name": name, "cluster": self.cluster}],
            "users": [{"name": name, "user": self.user}],
        }
        self.sets = [{"metadata": {"name": env, "namespace": "argocd",
                                   "labels": {"app.kubernetes.io/part-of": "jaypay"}},
                      "spec": {"generators": [{"git": {"repoURL": "file:///jaypay/git/jaypay.git"}}]}}
                     for env in ("platform", "local")]

        self.apps = []
        self.namespaces = [{"metadata": {"name": "platform", "labels": {"jaypay.io/environment": "local"}}}]
        for item in self.sets:
            name = item["metadata"]["name"]
            spec = {"project": name, "destination": {"namespace": name, "server": "https://kubernetes.default.svc"},
                    "source": {"repoURL": "file:///jaypay/git/jaypay.git", "targetRevision": "local"}}
            if name == "platform":
                spec["source"]["helm"] = {"parameters": [
                    {"name": "clusterEnvironment", "value": "local", "forceString": True}]}
            item["spec"]["template"] = {"spec": spec}
            self.apps.append({"spec": json.loads(json.dumps(spec))})

    def launch(self):
        for name, items in (("apps", self.apps), ("namespaces", self.namespaces)):
            (self.root / name).write_text(json.dumps({"items": items}))
        (self.root / "config").write_text(json.dumps(self.config))
        (self.root / "sets").write_text(json.dumps({"items": self.sets}))
        return subprocess.run([sys.executable, str(Path(__file__).resolve().with_name("argocd_ui.py"))],
                              cwd=self.root, env={"PATH": f"{self.root}:/usr/bin:/bin", "HOME": str(self.root),
                                                  "KUBECONFIG": "/other", "ARGOCD_OPTS": "--address 0.0.0.0",
                                                  "ARGOCD_SERVER": "other.invalid", "KUBERNETES_MASTER": "other.invalid",
                                                  "HTTPS_PROXY": "https://other.invalid"},
                              timeout=10, capture_output=True, text=True)

    def test_local(self):
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.root / "started").exists())
        calls = (self.root / "calls").read_text()
        self.assertNotIn("--raw", calls)
        self.assertNotIn("/other", calls)
        dashboard, = [line for line in calls.splitlines() if "admin dashboard" in line]
        for pair in ("--address 127.0.0.1", "--port 18080", "--namespace argocd", "--context kind-jaypay"):
            self.assertIn(pair, dashboard.replace("=", " "))
        home = Path((self.root / "home").read_text().strip())
        self.assertNotEqual(home, self.root)
        self.assertFalse(home.exists())

    def assert_refused(self):
        result = self.launch()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "started").exists())
        self.assertNotIn("private-error", result.stdout + result.stderr)

    def test_no_fallback_when_config_is_missing(self):
        self.file.unlink()
        self.assert_refused()

    def test_different_client_version(self):
        (self.root / "version").write_text("argocd: v3.6.70\n")
        self.assert_refused()

    def test_wrong_context(self):
        self.config["current-context"] = "dev"
        self.assert_refused()

    def test_remote_or_ambiguous_address_is_rejected_before_cluster_contact(self):
        for address in ("https://dev.invalid:6443", "https://127.0.0.1:6443@dev.invalid", "http://127.0.0.1:6443"):
            with self.subTest(address=address):
                self.cluster["server"] = address
                self.assert_refused()
                self.assertNotIn("get applicationsets", (self.root / "calls").read_text())

    def test_no_proxy_or_credential_plugin(self):
        self.cluster["proxy-url"] = "https://other.invalid"
        self.assert_refused()
        del self.cluster["proxy-url"]
        self.user["exec"] = {"command": "unexpected"}
        self.assert_refused()

    def test_inaccessible_inventory(self):
        (self.root / "forbidden").touch()
        self.assert_refused()

    def test_missing_development_mixed_or_duplicate_sets(self):
        platform, local = self.sets
        dev = {"metadata": {**local["metadata"], "name": "dev"}, "spec": local["spec"]}
        for sets in ([platform], [platform, dev], [platform, local, dev], [platform, local, local]):
            with self.subTest(count=len(sets)):
                self.sets = sets
                self.assert_refused()

    def test_dev_platform_despite_local_git(self):
        self.sets[0]["spec"]["template"]["spec"]["source"]["helm"]["parameters"][0]["value"] = "dev"
        self.assert_refused()

    def test_stale_app_after_set_removed(self):
        self.apps.append({"spec": {"project": "dev", "destination": {"namespace": "dev"}}})
        self.assert_refused()

    def test_wrong_platform_binding_or_inactive_namespace(self):
        self.namespaces.append({"metadata": {"name": "dev"}})
        self.assert_refused()
        self.namespaces.pop()
        self.namespaces[0]["metadata"]["labels"]["jaypay.io/environment"] = "dev"
        self.assert_refused()

    def test_wrong_destination(self):
        self.apps[1]["spec"]["destination"]["server"] = "https://other.invalid"
        self.assert_refused()

    def test_foreign_owner_or_source(self):
        self.sets[0]["metadata"]["labels"] = {}
        self.assert_refused()
        self.sets[0]["metadata"]["labels"] = {"app.kubernetes.io/part-of": "jaypay"}
        self.sets[0]["spec"]["generators"][0]["git"]["repoURL"] = "https://other.invalid"
        self.assert_refused()

    def test_interrupted_dashboard_cleans_up(self):
        (self.root / "interrupt").touch()
        self.assertEqual(self.launch().returncode, 130)
        self.assertFalse(Path((self.root / "home").read_text().strip()).exists())

    def test_failed_bind_cleans_up_and_can_be_retried(self):
        busy = self.root / "busy"
        busy.touch()
        self.assertNotEqual(self.launch().returncode, 0)
        self.assertFalse(Path((self.root / "home").read_text().strip()).exists())
        busy.unlink()
        self.assertEqual(self.launch().returncode, 0)


if __name__ == "__main__":
    unittest.main()
