import fcntl
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
import uuid

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verify"))

import service_images

ROOT = pathlib.Path(__file__).resolve().parents[2]
CHART_REVISION = "3d04049" + "0" * 33
PLANTED_CONTENT = uuid.uuid4().hex
DIGEST = "sha256:" + "4" * 64

KUBECTL = """#!/usr/bin/env bash
echo "kubectl $*" >>"$FAKE_STATE/calls"
case "$*" in
  *"get namespace platform "*) echo "$FAKE_PLATFORM" ;;
  *"get pvc "*) echo "$FAKE_PVC" ;;
  *"get namespace "*) echo "$FAKE_NAMESPACE"; exit "${FAKE_STATUS:-0}" ;;
  *"get applications.argoproj.io "*) echo "$FAKE_APP" ;;
  *"get crd "*) echo "$FAKE_CRD" ;;
  *"get applicationsets.argoproj.io "*) echo "$FAKE_SET" ;;
  *"create secret"*) echo "kind: Secret" ;;
  *"label --local"*) cat ;;
  *apply*) cat >/dev/null ;;
esac
"""

DOCKER = """#!/usr/bin/env bash
echo "docker $*" >>"$FAKE_STATE/calls"
case "$1" in
  ps) echo jaypay-control-plane ;;
  inspect) echo "/backup$PWD/build/k8s/git:/jaypay/git" ;;
  *) echo "kind: ApplicationSet" ;;
esac
"""


def git(path, *args):
    subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *args],
                   cwd=path, check=True, capture_output=True)


class EnvironmentRepository(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = pathlib.Path(directory.name)
        self.root = self.work / "jaypay"
        for path in ["scripts/cluster/k8s.sh", "scripts/cluster/k8s-lib.sh", "scripts/verify/verify.sh", "scripts/verify/service_images.py", "infra/docker/service-images.yaml", *[str(p.relative_to(ROOT)) for p in ROOT.glob("deploy/envs/*/gitops.yaml")]]:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / path, self.root / path)
        for name, script in (("kubectl", KUBECTL), ("docker", DOCKER)):
            fake = self.work / name
            fake.write_text(script)
            fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
        self.key = self.work / "deploy-key"
        self.key.write_text(PLANTED_CONTENT)
        self.environments = self.work / "environments"
        self.environments.mkdir()
        git(self.environments, "init", "--quiet", "--initial-branch", "main")
        self.write("dev/charts.yaml", f"chartRevision: {CHART_REVISION}\n")
        self.write("dev/service.yaml",
                   f"image:\n  tag: 0.8.0-rc.2c97a3a\n  digests:\n    first-service: {DIGEST}\n")
        self.write("dev/service/first-service.yaml", "env:\n  OTEL_SERVICE_NAME: first\n")

    def write(self, path, content):
        target = self.environments / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
        git(self.environments, "add", path)
        git(self.environments, "commit", "--quiet", "-m", f"change {path}")

    def run_step(self, command="environment-repository", **variables):
        env = {key: value for key, value in os.environ.items() if not key.startswith("K8S_ENV_REPO")}
        env.update(PATH=f"{self.work}:{os.environ['PATH']}", FAKE_STATE=str(self.work), HOME=str(self.work), **variables)
        result = subprocess.run([str(self.root / "scripts" / "cluster" / "k8s.sh"), command],
                                capture_output=True, text=True, env=env, timeout=60)
        calls = self.work / "calls"
        return result, calls.read_text() if calls.exists() else ""

    def connected(self):
        return self.run_step(K8S_ENV_REPO=f"file://{self.environments}", K8S_ENV_REPO_KEY=str(self.key))

    def test_without_an_environment_repository_the_credential_is_removed_and_nothing_is_rendered(self):
        result, calls = self.run_step()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("delete secret environment-repository", calls)
        self.assertNotIn("docker", calls)

    def test_prod_cannot_substitute_for_missing_dev(self):
        git(self.environments, "mv", "dev", "prod")
        git(self.environments, "commit", "--quiet", "-m", "prod only")
        result, calls = self.connected()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev", result.stderr)
        self.assertNotIn("kubectl", calls)
        self.assertNotIn("docker", calls)

    def test_smoke_rejects_an_inactive_environment_before_forwarding(self):
        result, calls = self.run_step(command="smoke", K8S_SMOKE_ENVS="prod")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_SMOKE_ENVS", result.stderr)
        self.assertNotIn("kubectl", calls)

    def test_overlapping_start_stops_before_rendering_and_can_retry_after_unlock(self):
        state = self.work / ".cache" / "jaypay"
        state.mkdir(parents=True)
        (self.root / "scripts/verify/verify.sh").write_text("#!/usr/bin/env bash\nexit 1\n")
        with (state / "jaypay.lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            result, calls = self.run_step(command="up")
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("cannot lock", result.stderr)
            self.assertEqual(calls, "")
        result, calls = self.run_step()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("get namespace", calls)

    def test_down_preserves_another_worktrees_cluster(self):
        kind = self.work / "kind"
        kind.write_text(KUBECTL.replace("kubectl", "kind"))
        kind.chmod(kind.stat().st_mode | stat.S_IEXEC)
        result, calls = self.run_step(command="down")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not mount", result.stderr)
        self.assertNotIn("delete cluster", calls)

    def test_conflicts_and_read_errors_preserve_the_cluster(self):
        for variables in (dict(FAKE_NAMESPACE="namespace/dev"), dict(FAKE_STATUS="1"),
                          dict(FAKE_PVC="data-prometheus-0 dev"), dict(FAKE_PLATFORM="platform dev"),
                          dict(FAKE_CRD="crd/applications.argoproj.io", FAKE_APP="other prod"),
                          dict(FAKE_CRD="crd/applicationsets.argoproj.io", FAKE_SET="applicationset/prod")):
            with self.subTest(variables=variables):
                result, calls = self.run_step(**variables)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("get namespace dev staging prod", calls)
                self.assertNotIn("delete", calls)
                self.assertNotIn("apply", calls)

    def test_dev_rejects_the_local_scale_check(self):
        result, calls = self.run_step(command="gitops-check", K8S_ENV_REPO=str(self.environments), K8S_ENV_REPO_KEY=str(self.key))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("local", result.stderr)
        self.assertNotIn("scale", calls)

    def test_incomplete_settings_stop_before_probing(self):
        for command in ("policy-check", "gitops-check"):
            result, calls = self.run_step(command, K8S_ENV_REPO_KEY=str(self.key))
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("K8S_ENV_REPO", result.stderr)
            self.assertEqual(calls, "")

    def test_a_repository_without_its_key_fails(self):
        result, calls = self.run_step(K8S_ENV_REPO=f"file://{self.environments}")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("K8S_ENV_REPO_KEY", result.stderr)
        self.assertNotIn("secret", calls)

    def test_the_key_reaches_the_cluster_as_a_file_path_and_never_as_its_content(self):
        result, calls = self.connected()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"--from-file=sshPrivateKey={self.key}", calls)
        self.assertIn("argocd.argoproj.io/secret-type=repository", calls)
        self.assertNotIn(PLANTED_CONTENT, calls + result.stdout + result.stderr)

    def test_dev_alone_reads_the_repository(self):
        result, calls = self.connected()

        self.assertEqual(result.returncode, 0, result.stderr)
        renders = [line for line in calls.splitlines() if line.startswith("docker ")]
        self.assertEqual(len(renders), 2, calls)
        self.assertIn("-f deploy/envs/platform/gitops.yaml", renders[1])
        self.assertIn("--set-string clusterEnvironment=dev", renders[1])
        self.assertNotIn("environmentRepoURL=", renders[1])
        self.assertIn("-f deploy/envs/dev/gitops.yaml", renders[0])
        self.assertIn(f"environmentRepoURL=file://{self.environments}", renders[0])
        self.assertEqual((self.root / "build/k8s/dev-gitops.yaml").read_text(), "kind: ApplicationSet\n")
        self.assertNotIn("prod", result.stdout)

    def test_prod_with_values_is_never_read(self):
        self.write("prod/service/example.yaml", "replicas: 1\n")

        result, calls = self.connected()

        self.assertEqual(result.returncode, 0, result.stderr)
        renders = [line for line in calls.splitlines() if line.startswith("docker ")]
        self.assertEqual(len(renders), 2, calls)
        self.assertIn("-f deploy/envs/platform/gitops.yaml", renders[1])
        self.assertIn("--set-string clusterEnvironment=dev", renders[1])
        self.assertNotIn("environmentRepoURL=", renders[1])
        self.assertIn("-f deploy/envs/dev/gitops.yaml", renders[0])
        self.assertNotIn("prod", result.stdout)

    def test_a_values_file_that_never_pulls_its_image_fails(self):
        self.write("dev/frontend.yaml", "image:\n  tag: v0.8.0\n  pullPolicy: Never\n")

        result, calls = self.connected()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/frontend.yaml", result.stderr)
        self.assertNotIn("docker", calls)

    def test_a_working_tree_image_fails(self):
        self.write("dev/frontend.yaml", "image:\n  tag: working-tree\n")

        result, _ = self.connected()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/frontend.yaml", result.stderr)

    def test_a_workload_whose_image_has_no_digest_fails(self):
        self.write("dev/service/second-service.yaml", "replicas: 1\n")

        result, calls = self.connected()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/service.yaml", result.stderr)
        self.assertIn("second-service", result.stderr)
        self.assertNotIn("first-service", result.stderr)
        self.assertNotIn("docker", calls)

    def test_a_chart_revision_that_is_not_a_full_commit_fails(self):
        self.write("dev/charts.yaml", "chartRevision: v0.8.0\n")

        result, calls = self.connected()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/charts.yaml", result.stderr)
        self.assertNotIn("docker", calls)

    def test_a_repository_with_no_environment_fails(self):
        git(self.environments, "rm", "--quiet", "-r", "dev")
        self.write("README.md", "empty\n")

        result, _ = self.connected()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev", result.stderr)

    def checked_environments(self, **variables):
        python = self.work / "python3"
        python.write_text('#!/usr/bin/env bash\nif [ "$1" != -c ]; then echo "$3" >>"$FAKE_STATE/checked"; fi\n')
        python.chmod(python.stat().st_mode | stat.S_IEXEC)
        for env in ["platform", "platform-dev", "local", "dev", "prod"]:
            rendered = self.root / "build" / "charts" / f"{env}.json"
            rendered.parent.mkdir(parents=True, exist_ok=True)
            rendered.write_text("{}")
        env = {key: value for key, value in os.environ.items() if not key.startswith("K8S_ENV_REPO")}
        env.update(PATH=f"{self.work}:{os.environ['PATH']}", FAKE_STATE=str(self.work), HOME=str(self.work), **variables)
        result = subprocess.run([str(self.root / "scripts" / "cluster" / "k8s.sh"), "policy-check"],
                                capture_output=True, text=True, env=env, timeout=60)
        checked = self.work / "checked"
        return result, [pathlib.Path(line).stem for line in checked.read_text().split()] if checked.exists() else []

    def test_without_an_environment_repository_the_cluster_runs_platform_and_local_only(self):
        result, checked = self.checked_environments()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(checked, ["platform", "local"])

    def test_with_an_environment_repository_only_platform_and_dev_run(self):
        result, checked = self.checked_environments(K8S_ENV_REPO=f"file://{self.environments}", K8S_ENV_REPO_KEY=str(self.key))

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(checked, ["platform-dev", "dev"])


if __name__ == "__main__":
    unittest.main()
