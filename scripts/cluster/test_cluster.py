import os
import pathlib
import shutil
import stat
import subprocess
import tempfile
import unittest
import uuid

ROOT = pathlib.Path(__file__).resolve().parents[2]
CHART_REVISION = "5d04166" + "0" * 33
PLANTED_KEY = uuid.uuid4().hex
PLANTED_VALUE = uuid.uuid4().hex
DIGEST = "sha256:" + "4" * 64
CONTEXT = "a-cluster-that-exists"

KUBECTL = """#!/usr/bin/env bash
echo "kubectl $*" >>"$FAKE_STATE/calls"
case "$*" in
  *"get storageclass"*) cat "$FAKE_STATE/storage-classes" 2>/dev/null ;;
  *"get csidriver"*) [ -e "$FAKE_STATE/ebs" ] ;;
  *"get applicationsets"*) cat "$FAKE_STATE/applicationsets" 2>/dev/null ;;
  *"get applications"*) cat "$FAKE_STATE/applications" 2>/dev/null ;;
  *"get services"*|*"get persistentvolumes"*) ;;
  *"get pods --all-namespaces"*) echo '{"items": []}' ;;
  *"create secret"*|*"create namespace"*) echo "kind: Made" ;;
  *"label --local"*) cat ;;
  *"exec caller"*) [ ! -e "$FAKE_STATE/refused" ] || [ -e "$FAKE_STATE/unenforced" ] ;;
  *"jsonpath={.status.podIP}"*) echo 10.0.0.7 ;;
  *"delete namespace jaypay-policy-enforcement"*) rm -f "$FAKE_STATE/refused" ;;
  *"--filename -"*) if grep -q refuse-every-caller; then touch "$FAKE_STATE/refused"; fi ;;
esac
"""

DOCKER = """#!/usr/bin/env bash
echo "docker $*" >>"$FAKE_STATE/calls"
echo "kind: ApplicationSet"
"""

REFUSED = """#!/usr/bin/env bash
echo "$(basename "$0") $*" >>"$FAKE_STATE/calls"
exit 1
"""


def git(path, *args):
    return subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *args],
                          cwd=path, check=True, capture_output=True, text=True).stdout.strip()


class AClusterThatExists(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = pathlib.Path(directory.name)
        self.root = self.work / "jaypay"
        copied = ["scripts/cluster/cluster.sh", "scripts/cluster/enforcement.py", "infra/docker/otel-collector/Dockerfile", "scripts/cluster/k8s-lib.sh", "scripts/verify/verify.sh", "scripts/cluster/pod_restarts.py",
                  "deploy/cluster/ebs-storage-class.yaml",
                  *[str(p.relative_to(ROOT)) for p in ROOT.glob("deploy/envs/*/gitops.yaml")]]
        for path in copied:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / path, self.root / path)
        for name in ("argocd/cluster.yaml", "envoy-gateway/local.yaml", "external-secrets/cluster.yaml", "kyverno-cluster/kyverno.yaml"):
            rendered = self.root / "build/charts" / name
            rendered.parent.mkdir(parents=True, exist_ok=True)
            rendered.write_text("kind: Installed\n")
        for name, script in (("kubectl", KUBECTL), ("docker", DOCKER), ("kind", REFUSED)):
            fake = self.work / name
            fake.write_text(script)
            fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
        self.key = self.work / "deploy-key"
        self.key.write_text(PLANTED_KEY)
        self.secrets = self.work / "secrets.env"
        self.secrets.write_text(f"SOMETHING={PLANTED_VALUE}\n")
        (self.work / "storage-classes").write_text("standard\n")
        self.environments = self.work / "environments"
        self.environments.mkdir()
        git(self.environments, "init", "--quiet", "--initial-branch", "main")
        self.write("platform/charts.yaml", f"chartRevision: {CHART_REVISION}\n")
        self.write("platform/dependency/grafana.yaml", "replicas: 1\n")
        self.write("dev/charts.yaml", f"chartRevision: {CHART_REVISION}\n")
        self.write("dev/service.yaml", f"image:\n  tag: 0.13.0-rc.5d04166\n  digests:\n    first-service: {DIGEST}\n")
        self.write("dev/service/first-service.yaml", "replicas: 1\n")
        self.synced()

    def write(self, path, content):
        target = self.environments / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
        git(self.environments, "add", path)
        git(self.environments, "commit", "--quiet", "-m", f"change {path}")

    def synced(self, state="Synced Healthy", more=()):
        head = git(self.environments, "rev-parse", "HEAD")
        (self.work / "applications").write_text("".join(
            f"{name} {CHART_REVISION} {head} {state}\n" for name in ("platform-grafana", "dev-first-service", *more)))

    def stored_secrets(self, *envs):
        for env in envs:
            self.write(f"{env}/secrets.yaml", "region: ap-northeast-1\n")
            self.write(f"{env}/secrets/jaypay.yaml", f"from: a-cluster/{env}\n")
        self.synced(more=[f"{env}-jaypay" for env in envs])

    def run_command(self, command="hand-over", **variables):
        env = {key: value for key, value in os.environ.items() if not key.startswith("K8S_")}
        env.update(PATH=f"{self.work}:{os.environ['PATH']}", FAKE_STATE=str(self.work), K8S_POLL="0", **variables)
        result = subprocess.run([str(self.root / "scripts" / "cluster" / "cluster.sh"), command],
                                capture_output=True, text=True, env=env, timeout=120,
                                stdin=subprocess.DEVNULL)
        calls = self.work / "calls"
        return result, calls.read_text() if calls.exists() else ""

    def handed_over(self, **variables):
        given = dict(K8S_CONTEXT=CONTEXT, K8S_ENV_REPO=f"file://{self.environments}", K8S_ENV_REPO_KEY=str(self.key),
                     K8S_SECRETS=str(self.secrets))
        given.update(variables)
        return self.run_command(**{key: value for key, value in given.items() if value is not None})

    def test_without_a_context_nothing_is_touched(self):
        result, calls = self.handed_over(K8S_CONTEXT=None)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_CONTEXT", result.stderr)
        self.assertEqual(calls, "")

    def test_without_the_environment_repository_nothing_is_touched(self):
        result, calls = self.handed_over(K8S_ENV_REPO=None)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_ENV_REPO", result.stderr)
        self.assertEqual(calls, "")

    def test_without_the_file_of_secret_values_nothing_is_touched(self):
        result, calls = self.handed_over(K8S_SECRETS=str(self.work / "missing.env"))

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_SECRETS", result.stderr)
        self.assertEqual(calls, "")

    def test_without_a_file_an_environment_that_stores_no_secrets_is_refused_before_the_cluster_is_touched(self):
        self.stored_secrets("dev")

        result, calls = self.handed_over(K8S_SECRETS=None)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_SECRETS", result.stderr)
        self.assertIn("platform", result.stderr)
        self.assertEqual(calls, "")

    def test_an_environment_that_stores_its_secrets_gets_no_secret_from_the_file(self):
        self.stored_secrets("dev")

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"--namespace platform create secret generic jaypay --from-env-file={self.secrets}", calls)
        self.assertNotIn("--namespace dev create secret generic jaypay", calls)
        self.assertIn("create namespace dev ", calls)

    def test_when_every_environment_stores_its_secrets_no_file_is_needed(self):
        self.stored_secrets("platform", "dev")

        result, calls = self.handed_over(K8S_SECRETS=None)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("create secret generic jaypay", calls)

    def test_external_secrets_operator_runs_before_the_application_sets_when_an_environment_stores_its_secrets(self):
        self.stored_secrets("dev")

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        operator = calls.index("--filename build/charts/external-secrets/cluster.yaml")
        ready = calls.index("--namespace external-secrets wait ")
        first_set = calls.index("--filename build/cluster/platform.yaml")
        self.assertLess(operator, ready)
        self.assertLess(ready, first_set)

    def test_without_stored_secrets_external_secrets_operator_is_not_installed(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("external-secrets", calls)

    def test_every_call_names_the_context_and_nothing_starts_a_cluster_or_loads_an_image(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        kubectl = [line for line in calls.splitlines() if line.startswith("kubectl ")]
        self.assertTrue(kubectl)
        self.assertEqual([line for line in kubectl if f"--context {CONTEXT} " not in line], [])
        self.assertNotIn("kind ", calls)
        self.assertEqual([line for line in calls.splitlines() if line.startswith("docker ") and " template gitops " not in line], [])

    def test_the_environments_of_the_repository_get_a_namespace_the_secret_and_an_application_set(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        for env in ("platform", "dev"):
            self.assertIn(f"create namespace {env} ", calls)
            self.assertIn(f"--namespace {env} create secret generic jaypay --from-env-file={self.secrets}", calls)
            self.assertIn(f"-f deploy/envs/{env}/gitops.yaml", calls)
            self.assertIn(f"apply --server-side --filename build/cluster/{env}.yaml", calls)
        self.assertNotIn("prod", calls)
        renders = [line for line in calls.splitlines() if " template gitops " in line]
        self.assertEqual(len(renders), 2, calls)
        self.assertIn(f"environmentRepoURL=file://{self.environments}", renders[0])
        self.assertIn("pollSeconds=180", renders[0])

    def test_staging_of_the_repository_is_handed_over_though_this_repository_holds_no_values_of_it(self):
        self.assertFalse((ROOT / "deploy/envs/staging").exists())
        self.write("staging/charts.yaml", f"chartRevision: {CHART_REVISION}\n")
        self.write("staging/service.yaml", f"image:\n  tag: 0.13.0-rc.5d04166\n  digests:\n    first-service: {DIGEST}\n")
        self.write("staging/service/first-service.yaml", "replicas: 1\n")
        self.synced(more=["staging-first-service"])

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("create namespace staging ", calls)
        self.assertIn(f"--namespace staging create secret generic jaypay --from-env-file={self.secrets}", calls)
        self.assertIn("apply --server-side --filename build/cluster/staging.yaml", calls)
        render = [line for line in calls.splitlines() if " template gitops " in line and "environment=staging" in line]
        self.assertEqual(len(render), 1, calls)
        self.assertIn("--namespace staging ", render[0])
        self.assertIn("namespace=staging", render[0])
        self.assertIn("3 of 3 applications of platform dev staging", result.stdout)

    def test_an_environment_whose_directory_holds_no_values_is_skipped(self):
        self.write("prod/README.md", "nothing runs here yet\n")
        self.write("staging/.gitkeep", "")
        self.synced()

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("prod", calls)
        self.assertNotIn("staging", calls)
        self.assertIn("2 of 2 applications of platform dev ", result.stdout)

    def test_argo_cd_and_envoy_gateway_are_installed_before_the_application_sets(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        argocd = calls.index("--filename build/charts/argocd/cluster.yaml")
        gateway = calls.index("--filename build/charts/envoy-gateway/local.yaml")
        first_set = calls.index("--filename build/cluster/platform.yaml")
        self.assertLess(argocd, first_set)
        self.assertLess(gateway, first_set)
        self.assertNotIn("argocd/local.yaml", calls)

    def test_kyverno_checks_every_environment_but_platform_by_refusal_before_the_application_sets(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        kyverno = calls.index("--filename build/charts/kyverno-cluster/kyverno.yaml")
        ready = calls.index("wait imagevalidatingpolicy --all --for=jsonpath={.status.conditionStatus.ready}=true")
        platform = calls.index("label namespace platform jaypay/image-provenance=warn --overwrite")
        dev = calls.index("label namespace dev jaypay/image-provenance=deny --overwrite")
        first_set = calls.index("--filename build/cluster/platform.yaml")
        self.assertLess(kyverno, ready)
        self.assertLess(ready, platform)
        self.assertLess(platform, first_set)
        self.assertLess(dev, first_set)
        self.assertNotIn("kyverno-local", calls)

    def test_a_cluster_that_enforces_no_network_policy_is_refused_before_anything_is_installed(self):
        (self.work / "unenforced").write_text("")

        result, calls = self.handed_over(K8S_ENFORCEMENT_SECONDS="5")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not enforce NetworkPolicy", result.stderr)
        self.assertNotIn("--filename build/charts/argocd/cluster.yaml", calls)
        self.assertIn("delete namespace jaypay-policy-enforcement", calls)

    def test_a_cluster_that_enforces_network_policy_is_handed_over_and_the_probe_is_removed(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("NetworkPolicy is enforced", result.stdout)
        self.assertLess(calls.index("delete namespace jaypay-policy-enforcement"), calls.index("--filename build/charts/argocd/cluster.yaml"))

    def test_the_key_and_the_secret_values_reach_the_cluster_as_file_paths_only(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"--from-file=sshPrivateKey={self.key}", calls)
        everything = calls + result.stdout + result.stderr
        self.assertNotIn(PLANTED_KEY, everything)
        self.assertNotIn(PLANTED_VALUE, everything)

    def test_a_cluster_with_a_default_storage_class_keeps_it(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("ebs-storage-class.yaml", calls)

    def test_a_cluster_with_the_ebs_driver_and_no_default_storage_class_gets_one(self):
        (self.work / "storage-classes").write_text("")
        (self.work / "ebs").write_text("")

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--filename deploy/cluster/ebs-storage-class.yaml", calls)

    def test_a_cluster_without_a_default_storage_class_and_without_the_ebs_driver_is_refused(self):
        (self.work / "storage-classes").write_text("")

        result, calls = self.handed_over()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("default storage class", result.stderr)
        self.assertNotIn("create namespace", calls)

    def test_an_environment_without_a_pinned_chart_revision_is_refused_before_the_cluster_changes(self):
        self.write("dev/charts.yaml", "chartRevision: develop\n")

        result, calls = self.handed_over()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("chartRevision", result.stderr)
        self.assertNotIn("apply", calls)
        self.assertNotIn("create", calls)

    def test_an_environment_that_names_a_working_tree_image_is_refused(self):
        self.write("dev/service.yaml", f"image:\n  tag: working-tree\n  digests:\n    first-service: {DIGEST}\n")

        result, calls = self.handed_over()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/service.yaml", result.stderr)
        self.assertNotIn("apply", calls)

    def test_a_values_file_that_never_pulls_its_image_is_refused(self):
        self.write("dev/frontend.yaml", "image:\n  tag: v0.8.0\n  pullPolicy: Never\n")

        result, calls = self.handed_over()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/frontend.yaml", result.stderr)
        self.assertNotIn("apply", calls)

    def test_a_workload_whose_image_has_no_digest_is_refused(self):
        self.write("dev/service/second-service.yaml", "replicas: 1\n")

        result, calls = self.handed_over()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/service.yaml", result.stderr)
        self.assertIn("second-service", result.stderr)
        self.assertNotIn("first-service", result.stderr)
        self.assertNotIn("apply", calls)

    def test_a_repository_without_a_directory_of_an_environment_is_refused(self):
        empty = self.work / "empty"
        empty.mkdir()
        git(empty, "init", "--quiet", "--initial-branch", "main")
        git(empty, "commit", "--quiet", "--allow-empty", "-m", "nothing")

        result, calls = self.handed_over(K8S_ENV_REPO=f"file://{empty}")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("platform", result.stderr)
        self.assertNotIn("apply", calls)

    def test_it_waits_until_every_application_runs_what_the_repository_holds(self):
        self.synced("OutOfSync Progressing")

        result, _ = self.handed_over(K8S_TIMEOUT="2")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("0 of 2", result.stderr)

    def test_taking_the_cluster_down_needs_its_words(self):
        result, calls = self.run_command("down", K8S_CONTEXT=CONTEXT)

        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"down {CONTEXT}", result.stderr)
        self.assertEqual(calls, "")

    def test_down_deletes_the_environments_before_the_gateway_and_argo_cd(self):
        (self.work / "applicationsets").write_text("platform\ndev\nstaging\n")

        result, calls = self.run_command("down", K8S_CONTEXT=CONTEXT, K8S_CONFIRM=f"down {CONTEXT}")

        self.assertEqual(result.returncode, 0, result.stderr)
        sets = calls.index("delete applicationsets")
        dev = calls.index("delete namespace dev")
        operator = calls.index("delete namespace external-secrets")
        controller = calls.index("--namespace kyverno delete deployment kyverno-admission-controller")
        webhooks = calls.index("delete validatingwebhookconfiguration,mutatingwebhookconfiguration --selector webhook.kyverno.io/managed-by=kyverno")
        kyverno = calls.index("delete namespace kyverno")
        gateway = calls.index("delete namespace envoy-gateway-system")
        argocd = calls.index("delete namespace argocd")
        staging = calls.index("delete namespace staging")
        self.assertLess(sets, dev)
        self.assertLess(staging, operator)
        self.assertLess(dev, operator)
        self.assertLess(operator, controller)
        self.assertLess(controller, webhooks)
        self.assertLess(webhooks, kyverno)
        self.assertLess(kyverno, gateway)
        self.assertLess(gateway, argocd)
        self.assertEqual([line for line in calls.splitlines() if f"--context {CONTEXT} " not in line], [])

    def test_down_needs_no_rendered_install(self):
        shutil.rmtree(self.root / "build")

        result, calls = self.run_command("down", K8S_CONTEXT=CONTEXT, K8S_CONFIRM=f"down {CONTEXT}")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("delete namespace kyverno", calls)
        self.assertIn("safe to destroy", result.stdout)
        self.assertNotIn("build/charts", calls)


if __name__ == "__main__":
    unittest.main()
