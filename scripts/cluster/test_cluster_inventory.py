import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import cluster_inventory


CHARTS = "c" * 40
ENVIRONMENT = "e" * 40


def inventory(env, revision=ENVIRONMENT, files=None):
    if files is None:
        files = ["charts.yaml", "admission-policy.yaml", "admission-policy/pods.yaml", "service.yaml", "service/example.yaml"]
    with patch.object(cluster_inventory, "snapshot", return_value=(revision, [f"{env}/{path}" for path in files])):
        return cluster_inventory.expected("clone", env, CHARTS, "charts", "values", "main")


def application(env, policy=True, revision=ENVIRONMENT):
    group, name = ("admission-policy", "pods") if policy else ("service", "example")
    helm = {"releaseName": name, "valueFiles": [f"$values/{env}/{group}.yaml", f"$values/{env}/{group}/{name}.yaml"]}
    if env == "platform":
        helm["parameters"] = [{"name": "clusterEnvironment", "value": "dev", "forceString": True}]
    sources = [{"repoURL": "charts", "targetRevision": CHARTS, "path": f"deploy/charts/{group}", "helm": helm},
               {"repoURL": "values", "targetRevision": revision, "ref": "values"}]
    return {"metadata": {"name": f"{env}-{name}"},
            "spec": {"project": env, "sources": sources,
                     "destination": {"namespace": env, "server": "https://kubernetes.default.svc"}},
            "status": {"sync": {"status": "Synced", "revisions": [CHARTS, ENVIRONMENT]}, "health": {"status": "Healthy"}}}


class BootstrapInventory(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.state = Path(directory.name)
        for env in ("platform", "dev"):
            (self.state / f"{env}-expected.json").write_text(json.dumps(inventory(env)))

    def ready(self, items, platform="policy", dev="policy"):
        with patch("sys.stdin", io.StringIO(json.dumps({"items": items}))), patch("sys.stdout", io.StringIO()):
            return cluster_inventory.converged(self.state, f"platform={platform}", f"dev={dev}")

    def test_only_one_policy_release_under_its_own_chart_is_allowed(self):
        base = ["charts.yaml", "service.yaml", "service/example.yaml", "admission-policy.yaml"]
        for extra in ([], ["service/pods.yaml"], ["admission-policy/wrong.yaml"],
                      ["admission-policy/pods.yaml", "admission-policy/extra.yaml"]):
            with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "admission-policy"):
                inventory("dev", files=base + extra)

    def test_only_policies_are_ready_before_expansion(self):
        both = [application("platform"), application("dev")]
        self.assertTrue(self.ready(both))
        self.assertFalse(self.ready(both[:1]))
        self.assertFalse(self.ready(both + [application("dev", False)]))
        self.assertFalse(self.ready(both, dev="pinned"))
        self.assertFalse(self.ready([application("platform"), application("dev", revision="main")]))

    def test_retry_can_finish_one_environment_without_shrinking_the_other(self):
        apps = [application("platform"), application("dev"), application("dev", False)]
        self.assertTrue(self.ready(apps, dev="pinned"))
        apps.append(application("platform", False))
        self.assertTrue(self.ready(apps, "pinned", "pinned"))
        for app in apps[1:3]:
            app["spec"]["sources"][1]["targetRevision"] = "main"
        self.assertTrue(self.ready(apps, "pinned", "tracking"))
        self.assertFalse(self.ready(apps, "tracking", "tracking"))

    def test_no_policy_overrides_or_wrong_destination_or_stale_health(self):
        for key, value in (("parameters", [{"name": "clusterEnvironment", "value": "prod", "forceString": True}]),
                           ("values", "validationActions: [Warn]"), ("ignoreMissingValueFiles", True)):
            app = application("platform")
            app["spec"]["sources"][0]["helm"][key] = value
            self.assertFalse(self.ready([app, application("dev")]))
        app = application("dev")
        app["spec"]["destination"]["namespace"] = "platform"
        self.assertFalse(self.ready([app, application("platform")]))
        app = application("dev")
        app["status"]["health"]["status"] = "Progressing"
        self.assertFalse(self.ready([app, application("platform")]))

    def test_two_commit_handover_is_rejected(self):
        (self.state / "dev-expected.json").write_text(json.dumps(inventory("dev", "a" * 40)))
        with self.assertRaisesRegex(ValueError, "same environment commit"):
            self.ready([application("dev"), application("platform")])
