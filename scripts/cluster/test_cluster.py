import fcntl
import json
import os
import pathlib
import shutil
import stat
import subprocess
import tempfile
import unittest
import uuid

ROOT = pathlib.Path(__file__).resolve().parents[2]
PLANTED_KEY = uuid.uuid4().hex
PLANTED_VALUE = uuid.uuid4().hex
DIGEST = "sha256:" + "4" * 64
CONTEXT = "a-cluster-that-exists"

KUBECTL = """#!/usr/bin/env bash
echo "kubectl $*" >>"$FAKE_STATE/calls"
case "$*" in
  *"get namespace platform "*) echo "$FAKE_PLATFORM" ;;
  *"get namespace "*) echo "$FAKE_OTHER" ;;
  *"get pvc "*) echo "$FAKE_PVC"; exit "${FAKE_PVC_STATUS:-0}" ;;
  *"get applications.argoproj.io dev-jaypay "*) echo "$FAKE_RETAINED" ;;
  *"get externalsecrets.external-secrets.io jaypay "*) echo "$FAKE_EXTERNAL" ;;
  *"get secret jaypay "*) echo "$FAKE_OWNER"; exit "${FAKE_READ:-0}" ;;
  *"get crd "*) echo "$FAKE_CRD" ;;
  *"get applications.argoproj.io "*) echo "$FAKE_APP" ;;
  *"get applicationsets.argoproj.io "*" --ignore-not-found -o json")
    set_name="$*"
    set_name=${set_name#*get applicationsets.argoproj.io }
    python3 "$FAKE_STATE/apps.py" "${set_name%% *}" ;;
  *"get applicationsets.argoproj.io "*) echo "$FAKE_SET" ;;
  *"patch applicationsets.argoproj.io "*" --type=json --patch-file build/cluster/"*)
    patch=${*: -1}
    name=${patch##*/}
    env=${name%%-*}
    [ "${FAKE_CRASH}" != "${name%.json}" ] || exit 1
    [ -s "$patch" ] || exit 1
    case "$name" in
      *-pinned.json) [ "$(cat "$FAKE_STATE/$env.phase")" = policy ] || exit 1
                     echo pinned >"$FAKE_STATE/$env.phase" ;;
      *-tracking.json) [ "$(cat "$FAKE_STATE/$env.phase")" = pinned ] || exit 1
                       echo tracking >"$FAKE_STATE/$env.phase" ;;
      *) exit 1 ;;
    esac ;;
  *"--filename build/cluster/"*)
    file=${*: -1}
    case "${file##*/}" in
      dev-*.yaml|platform-*.yaml|prod-*.yaml|dev.yaml|platform.yaml|prod.yaml)
        name=${file##*/}
        name=${name%.yaml}
        env=${name%%-*}
        case "$name" in
          *-project) ;;
          *-policy) [ "$FAKE_COMPETING" != "$env" ] || exit 1
                    echo policy >"$FAKE_STATE/$env.phase" ;;
          *-pinned) exit 1 ;;
          *) [ "$(cat "$FAKE_STATE/$env.phase")" = tracking ] || exit 1 ;;
        esac ;;
    esac ;;
  *"create --filename -"*) cat >"$FAKE_STATE/binding"; exit "${FAKE_RACE:-0}" ;;
  *"get storageclass"*) cat "$FAKE_STATE/storage-classes" 2>/dev/null ;;
  *"get csidriver"*) [ -e "$FAKE_STATE/ebs" ] ;;
  *"get applicationsets"*) cat "$FAKE_STATE/applicationsets" 2>/dev/null ;;
  *"get applications"*) python3 "$FAKE_STATE/apps.py" ;;
  *"get services"*|*"get persistentvolumes"*) ;;
  *"get pods --all-namespaces"*) echo '{"items": []}' ;;
  *"create secret"*|*"create namespace"*) echo "kind: Made" ;;
  *"label --local"*) cat; echo "$*" ;;
  *"exec caller"*) if [ -e "$FAKE_STATE/refused" ] && [ ! -e "$FAKE_STATE/unenforced" ]; then echo closed; else echo open; fi ;;
  *"exec control"*) echo open ;;
  *"delete networkpolicy allow-control-only"*) rm -f "$FAKE_STATE/refused" ;;
  *"jsonpath={.status.podIP}"*) echo 10.0.0.7 ;;
  *"delete namespace jaypay-policy-enforcement"*) rm -f "$FAKE_STATE/refused" ;;
  *"--filename -"*) if grep -q allow-control-only; then touch "$FAKE_STATE/refused"; fi ;;
esac
"""

APPS = """
import json
import os
from pathlib import Path
import sys

root = Path(os.environ["FAKE_STATE"])
revision = (root / "revision").read_text()
phases = {file.stem: file.read_text().strip() for file in root.glob("*.phase")}
if len(sys.argv) == 2:
    env = sys.argv[1]
    if env in phases:
        stage = phases[env]
        target = "main" if stage == "tracking" else revision
        paths = ["charts.yaml", "admission-policy/pods.yaml" if stage == "policy" else "*/*.yaml"]
        generators = [{"git": {"repoURL": os.environ["K8S_ENV_REPO"], "revision": target,
                               "files": [{"path": f"{env}/{path}"}]}} for path in paths]
        values = {"repoURL": os.environ["K8S_ENV_REPO"], "targetRevision": target, "ref": "values"}
        print(json.dumps({"metadata": {"name": env, "uid": f"uid-{env}"}, "spec": {
                          "syncPolicy": {"applicationsSync": "create-update"},
                          "template": {"spec": {"sources": [{}, values]}},
                          "generators": [{"matrix": {"generators": generators}}]}}))
else:
    apps = []
    for app in json.loads((root / "applications").read_text())["items"]:
        env = app["spec"]["project"]
        if env not in phases or phases[env] == "policy" and app["metadata"]["name"] != f"{env}-pods":
            continue
        if phases[env] != "tracking":
            app["spec"]["sources"][1]["targetRevision"] = revision
        apps.append(app)
    print(json.dumps({"items": apps}))
"""

NATIVE_GATE = """
import os
from pathlib import Path
import subprocess
import sys

root = Path(os.environ["FAKE_STATE"])
context, env = sys.argv[1:3]
with (root / "calls").open("a") as log:
    print("native gate", context, env, file=log)
if os.environ.get("FAKE_MOVE") == env:
    subprocess.run(["git", "-C", str(root / "environments"), "-c", "user.name=test", "-c", "user.email=test@example.invalid",
                    "commit", "--quiet", "--allow-empty", "-m", "move the branch"], check=True)
if os.environ.get("FAKE_BLOCK") == env:
    sys.exit(1)
"""

DOCKER = """#!/usr/bin/env bash
echo "docker $*" >>"$FAKE_STATE/calls"
case "$*" in
  *"template pods "*" -f /"*) exit 1 ;;
  *"template pods "*" -f "*) if [ -n "$FAKE_WEAK" ]; then echo "kind: Warn"; exit; fi ;;
esac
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
                  "scripts/cluster/gitops_parity.py", "scripts/cluster/cluster_inventory.py", "scripts/cluster/set_stage.py",
                  "deploy/cluster/ebs-storage-class.yaml",
                  *[str(p.relative_to(ROOT)) for p in ROOT.glob("deploy/envs/*/gitops.yaml")]]
        for path in copied:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / path, self.root / path)
        for name in ("argocd/cluster.yaml", "envoy-gateway/local.yaml", "external-secrets/cluster.yaml", "kyverno-cluster/kyverno.yaml"):
            rendered = self.root / "build/charts" / name
            rendered.parent.mkdir(parents=True, exist_ok=True)
            rendered.write_text("kind: Installed\n")
        self.gateway = self.root / "build/charts/envoy-gateway/local.yaml"
        self.gateway.write_text("    gateway.envoyproxy.io/owning-gateway-namespace: local\n")
        for name, script in (("kubectl", KUBECTL), ("docker", DOCKER), ("kind", REFUSED)):
            fake = self.work / name
            fake.write_text(script)
            fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
        (self.work / "apps.py").write_text(APPS)
        (self.root / "scripts/cluster/native_gate.py").write_text(NATIVE_GATE)
        self.key = self.work / "deploy-key"
        self.key.write_text(PLANTED_KEY)
        self.secrets = self.work / "secrets.env"
        self.secrets.write_text(f"SOMETHING={PLANTED_VALUE}\n")
        (self.work / "storage-classes").write_text("standard\n")
        self.environments = self.work / "environments"
        self.environments.mkdir()
        git(self.environments, "init", "--quiet", "--initial-branch", "main")
        git(self.root, "init", "--quiet", "--initial-branch", "main")
        schema = "deploy/charts/dependency/values.schema.json"
        (self.root / schema).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / schema, self.root / schema)
        git(self.root, "add", schema)
        git(self.root, "commit", "--quiet", "-m", "cluster-specific chart")
        self.revision = git(self.root, "rev-parse", "HEAD")
        self.write("platform/charts.yaml", f"chartRevision: {self.revision}\n")
        self.write("platform/dependency.yaml", "{}\n")
        self.write("platform/dependency/grafana.yaml", "replicas: 1\n")
        self.write("dev/charts.yaml", f"chartRevision: {self.revision}\n")
        self.write("dev/service.yaml", f"image:\n  tag: 0.13.0-rc.5d04166\n  digests:\n    first-service: {DIGEST}\n")
        self.write("dev/service/first-service.yaml", "replicas: 1\n")
        self.policy("platform")
        self.policy("dev")
        self.synced()

    def policy(self, env):
        self.write(f"{env}/admission-policy.yaml", "validationActions: [Deny, Audit]\n")
        self.write(f"{env}/admission-policy/pods.yaml", "unpinnedImages: []\n")

    def write(self, path, content):
        target = self.environments / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
        git(self.environments, "add", path)
        git(self.environments, "commit", "--quiet", "-m", f"change {path}")

    def synced(self, state="Synced Healthy", more=(), selected="dev"):
        head = git(self.environments, "rev-parse", "HEAD")
        (self.work / "revision").write_text(head)
        applications = []
        for name in ("platform-grafana", f"{selected}-first-service", "platform-pods", f"{selected}-pods", *more):
            group = {"platform-grafana": "dependency", f"{selected}-first-service": "service",
                     "platform-pods": "admission-policy", f"{selected}-pods": "admission-policy"}.get(name, "secrets")
            sync, health = state.split()
            env, release = name.split("-", 1)
            helm = {"releaseName": release, "valueFiles": [f"$values/{env}/{group}.yaml", f"$values/{env}/{group}/{release}.yaml"]}
            if env == "platform":
                helm["parameters"] = [{"name": "clusterEnvironment", "value": selected, "forceString": True}]
            sources = [{"repoURL": "https://github.com/chrysaor/jaypay-rs.git", "targetRevision": self.revision,
                        "path": f"deploy/charts/{group}", "helm": helm},
                       {"repoURL": f"file://{self.environments}", "targetRevision": "main", "ref": "values"}]
            applications.append({"metadata": {"name": name},
                                 "status": {"sync": {"revisions": [self.revision, head], "status": sync}, "health": {"status": health}},
                                 "spec": {"project": env, "sources": sources,
                                          "destination": {"namespace": env, "server": "https://kubernetes.default.svc"}}})
        (self.work / "applications").write_text(json.dumps({"items": applications}))

    def test_the_same_commits_from_another_repository_or_branch_do_not_count(self):
        listing = self.work / "applications"
        current = listing.read_text()
        for index in (0, 1):
            for field, other in (("repoURL", "https://example.invalid/other.git"), ("targetRevision", "other")):
                with self.subTest(source=index, field=field):
                    apps = json.loads(current)
                    apps["items"][0]["spec"]["sources"][index][field] = other
                    listing.write_text(json.dumps(apps))

                    result, _ = self.handed_over(K8S_TIMEOUT="0")

                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("3 of 4", result.stderr)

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
        given = dict(K8S_CONTEXT=CONTEXT, K8S_ENVIRONMENT="dev", K8S_ENV_REPO=f"file://{self.environments}", K8S_ENV_REPO_KEY=str(self.key),
                     K8S_SECRETS=str(self.secrets))
        given.update(variables)
        return self.run_command(**{key: value for key, value in given.items() if value is not None})

    def test_file_never_replaces_a_secret_under_operator_control(self):
        for values in (dict(FAKE_RETAINED="dev-jaypay"), dict(FAKE_EXTERNAL="jaypay"),
                       dict(FAKE_OWNER="ExternalSecret"), dict(FAKE_READ="1")):
            with self.subTest(state=values):
                result, calls = self.handed_over(FAKE_CRD="found", **values)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("create secret generic jaypay", calls)
                self.assertNotIn("apply", calls)

    def test_missing_policy_stops_before_any_cluster_access(self):
        git(self.environments, "rm", "dev/admission-policy/pods.yaml")
        git(self.environments, "commit", "-qm", "remove Dev policy")
        self.synced()
        result, calls = self.handed_over(K8S_TIMEOUT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("admission-policy", result.stderr)
        self.assertEqual(calls, "")

    def test_relaxed_policy_values_stop_before_the_first_write(self):
        result, calls = self.handed_over(FAKE_WEAK="1", K8S_TIMEOUT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Deny", result.stderr)
        self.assertNotIn("apply", calls)
        self.assertNotIn("create", calls)

    def test_another_installer_winning_creation_never_gets_its_set_overwritten(self):
        result, calls = self.handed_over(FAKE_COMPETING="platform", K8S_TIMEOUT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("create --field-manager=kubectl --filename build/cluster/platform-policy.yaml", calls)
        self.assertNotIn("apply --server-side --filename build/cluster/platform-policy.yaml", calls)
        self.assertNotIn("--patch-file build/cluster/platform-pinned.json", calls)
        self.assertNotIn("--filename build/cluster/platform.yaml", calls)

    def test_both_native_checks_precede_expansion_and_tracking(self):
        result, calls = self.handed_over(K8S_TIMEOUT="0")
        self.assertEqual(result.returncode, 0, result.stderr)
        for env in ("dev", "platform"):
            check = calls.index(f"native gate {CONTEXT} {env}")
            for other in ("dev", "platform"):
                self.assertLess(calls.index(f"--filename build/cluster/{other}-policy.yaml"), check)
                self.assertLess(check, calls.index(f"--patch-file build/cluster/{other}-pinned.json"))
                self.assertLess(calls.index(f"--patch-file build/cluster/{env}-pinned.json"),
                                calls.index(f"--patch-file build/cluster/{other}-tracking.json"))
            self.assertLess(calls.index(f"--patch-file build/cluster/{env}-tracking.json"),
                            calls.index(f"--filename build/cluster/{env}.yaml"))

    def test_failed_native_check_or_new_commit_keeps_both_sets_restricted(self):
        for failure in ("FAKE_BLOCK", "FAKE_MOVE"):
            with self.subTest(failure=failure):
                result, calls = self.handed_over(K8S_TIMEOUT="0", **{failure: "dev"})
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"native gate {CONTEXT} dev", calls)
                self.assertIn("environment branch changed" if failure == "FAKE_MOVE" else "native Pod rules", result.stderr)
                for env in ("dev", "platform"):
                    self.assertNotIn(f"--patch-file build/cluster/{env}-pinned.json", calls)
                    self.assertNotIn(f"--filename build/cluster/{env}.yaml", calls)
                    self.assertEqual((self.work / f"{env}.phase").read_text().strip(), "policy")
                (self.work / "calls").unlink()

    def test_a_retry_preserves_the_first_expansion_and_never_shrinks_tracking_sets(self):
        result, _ = self.handed_over(FAKE_CRASH="dev-pinned", K8S_TIMEOUT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.work / "platform.phase").read_text().strip(), "pinned")
        self.assertEqual((self.work / "dev.phase").read_text().strip(), "policy")
        (self.work / "calls").unlink()
        result, calls = self.handed_over(FAKE_CRASH="dev-tracking", K8S_TIMEOUT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("--patch-file build/cluster/platform-pinned.json", calls)
        self.assertEqual((self.work / "platform.phase").read_text().strip(), "tracking")
        self.assertEqual((self.work / "dev.phase").read_text().strip(), "pinned")
        for stage in ("pinned", "tracking"):
            (self.work / "calls").unlink()
            result, calls = self.handed_over(K8S_TIMEOUT="0")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn("--patch-file build/cluster/platform-tracking.json", calls)
            for env in ("dev", "platform"):
                self.assertIn(f"native gate {CONTEXT} {env}", calls)
                self.assertEqual((self.work / f"{env}.phase").read_text().strip(), "tracking")
                self.assertNotIn(f"--filename build/cluster/{env}-policy.yaml", calls)
                self.assertNotIn(f"--patch-file build/cluster/{env}-pinned.json", calls)
                if stage == "tracking":
                    self.assertNotIn(f"--patch-file build/cluster/{env}-tracking.json", calls)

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
        first_set = calls.index("--filename build/cluster/platform-policy.yaml")
        self.assertLess(operator, ready)
        self.assertLess(ready, first_set)

    def test_without_stored_secrets_external_secrets_operator_is_not_installed(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("get crd externalsecrets.external-secrets.io", calls)
        self.assertNotIn("--filename build/charts/external-secrets/cluster.yaml", calls)
        self.assertNotIn("--namespace external-secrets ", calls)

    def test_every_call_names_the_context_and_nothing_starts_a_cluster_or_loads_an_image(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        kubectl = [line for line in calls.splitlines() if line.startswith("kubectl ")]
        self.assertTrue(kubectl)
        self.assertEqual([line for line in kubectl if f"--context {CONTEXT} " not in line], [])
        self.assertNotIn("kind ", calls)
        self.assertEqual([line for line in calls.splitlines() if line.startswith("docker ")
                          and " template gitops " not in line and " template pods " not in line], [])

    def test_the_environments_of_the_repository_get_a_namespace_the_secret_and_an_application_set(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        for env in ("platform", "dev"):
            self.assertIn(f"create namespace {env} ", calls)
            self.assertIn(f"--namespace {env} create secret generic jaypay --from-env-file={self.secrets}", calls)
            self.assertIn(f"-f deploy/envs/{env}/gitops.yaml", calls)
            self.assertIn(f"apply --server-side --filename build/cluster/{env}.yaml", calls)
        self.assertNotIn("create namespace prod ", calls)
        renders = [line for line in calls.splitlines() if " template gitops " in line]
        revision = git(self.environments, "rev-parse", "HEAD")
        for env in ("platform", "dev"):
            selected = [line for line in renders if f"environment={env} " in line]
            self.assertTrue(any("policyOnly=true" in line and f"environmentRevision={revision}" in line for line in selected))
            self.assertTrue(any("environmentRevision=" not in line and "--show-only" not in line for line in selected))
        self.assertIn(f"environmentRepoURL=file://{self.environments}", renders[0])
        self.assertIn("pollSeconds=180", renders[0])

    def test_an_explicit_dev_or_prod_cluster_is_required_before_any_calls(self):
        for name in (None, "local", "platform", "staging", "DEV", "dev prod"):
            with self.subTest(environment=name):
                result, calls = self.handed_over(K8S_ENVIRONMENT=name)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("K8S_ENVIRONMENT", result.stderr)
                self.assertEqual(calls, "")

    def test_only_the_selected_environment_reaches_argo_even_when_others_are_populated(self):
        self.write("staging/service/first-service.yaml", "replicas: 1\n")
        self.write("prod/charts.yaml", f"chartRevision: {self.revision}\n")
        self.write("prod/service.yaml", (self.environments / "dev/service.yaml").read_text())
        self.write("prod/service/first-service.yaml", "replicas: 1\n")
        self.policy("prod")
        self.synced(selected="prod")
        result, calls = self.handed_over(K8S_ENVIRONMENT="prod")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("get namespace local dev staging ", calls)
        self.assertNotIn("create namespace dev ", calls)
        self.assertNotIn("create namespace staging ", calls)
        self.assertIn("create namespace prod ", calls)
        self.assertIn("4 of 4 applications of platform prod ", result.stdout)
        self.assertIn("--set-string clusterEnvironment=prod", calls)
        self.assertIn("jaypay.io/environment=prod", (self.work / "binding").read_text())
        self.assertIn("owning-gateway-namespace: prod", (self.root / "build/cluster/gateway-prod.yaml").read_text())

    def test_a_missing_selected_environment_cannot_be_replaced_by_another(self):
        result, calls = self.handed_over(K8S_ENVIRONMENT="prod")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("prod", result.stderr)
        self.assertEqual(calls, "")

    def test_the_previous_shared_platform_values_cannot_bootstrap_a_cluster(self):
        self.write("platform/dependency/prometheus.yaml", "scrapeNamespaces: [dev, staging, prod]\n")
        result, calls = self.handed_over(K8S_TIMEOUT="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("scrapeNamespaces", result.stderr)
        self.assertEqual(calls, "")

    def test_foreign_or_unidentified_state_and_unreadable_claims_stop_before_writes(self):
        for values in (dict(FAKE_PVC="data-prometheus-0 <none>"), dict(FAKE_PVC="data-grafana-0 prod"),
                       dict(FAKE_PVC_STATUS="1"), dict(FAKE_PLATFORM="platform <none>"),
                       dict(FAKE_PLATFORM="platform prod"), dict(FAKE_OTHER="namespace/local"),
                       dict(FAKE_CRD="found", FAKE_APP="other prod"), dict(FAKE_CRD="found", FAKE_SET="prod")):
            with self.subTest(state=values):
                result, calls = self.handed_over(**values)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("apply", calls)
                self.assertNotIn("create", calls)
                self.assertNotIn("delete", calls)

    def test_a_repeated_hand_over_keeps_the_environment_and_the_existing_claim(self):
        result, calls = self.handed_over(FAKE_PVC="data-prometheus-0 dev", FAKE_PLATFORM="platform dev")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("create namespace platform", calls)
        self.assertIn("--set-string clusterEnvironment=dev", calls)

    def test_a_second_handover_cannot_overwrite_the_first_rendered_platform(self):
        state = self.root / "build/cluster"
        state.mkdir(parents=True)
        with (state / "handover.lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            result, calls = self.handed_over()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot lock", result.stderr)
        self.assertEqual(calls, "")

    def test_a_lost_race_to_create_platform_never_relabels_the_namespace(self):
        result, calls = self.handed_over(FAKE_RACE="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("create --filename -", calls)
        self.assertNotIn("label namespace platform", calls)
        self.assertNotIn("apply", calls)

    def test_an_unscoped_gateway_blocks_handover(self):
        self.gateway.write_text("kind: Service\n")
        result, calls = self.handed_over()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("gateway-metrics", result.stderr)
        self.assertNotIn("apply", calls)
        self.assertNotIn("create", calls)

    def test_an_environment_whose_directory_holds_no_values_is_skipped(self):
        self.write("prod/README.md", "nothing runs here yet\n")
        self.write("staging/.gitkeep", "")
        self.synced()

        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("create namespace prod ", calls)
        self.assertNotIn("create namespace staging ", calls)
        self.assertIn("4 of 4 applications of platform dev ", result.stdout)

    def test_argo_cd_and_envoy_gateway_are_installed_before_the_application_sets(self):
        result, calls = self.handed_over()

        self.assertEqual(result.returncode, 0, result.stderr)
        argocd = calls.index("--filename build/charts/argocd/cluster.yaml")
        gateway = calls.index("--filename build/cluster/gateway-dev.yaml")
        first_set = calls.index("--filename build/cluster/platform-policy.yaml")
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
        first_set = calls.index("--filename build/cluster/platform-policy.yaml")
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

    def test_an_old_platform_chart_fails_before_namespace_creation(self):
        schema = "deploy/charts/dependency/values.schema.json"
        (self.root / schema).write_text('{"properties":{"scrapeNamespaces":{"type":"array"}}}')
        git(self.root, "commit", "-am", "old platform")
        self.write("platform/charts.yaml", f"chartRevision: {git(self.root, 'rev-parse', 'HEAD')}\n")
        self.synced()
        status = self.work / "applications"
        status.write_text(status.read_text().replace(self.revision, git(self.root, "rev-parse", "HEAD"), 1))
        result, calls = self.handed_over()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("clusterEnvironment", result.stderr)
        self.assertNotIn("kubectl", calls)

    def test_an_environment_without_a_pinned_chart_revision_is_refused_before_the_cluster_changes(self):
        self.write("dev/charts.yaml", "chartRevision: main\n")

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

    def test_a_healthy_application_of_the_same_count_cannot_replace_the_expected_one(self):
        listing = self.work / "applications"
        listing.write_text(listing.read_text().replace("dev-first-service", "dev-former-service"))

        result, _ = self.handed_over(K8S_TIMEOUT="0")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("3 of 4", result.stderr)

    def test_healthy_apps_from_a_different_chart_or_revision_do_not_count(self):
        listing = self.work / "applications"
        current = listing.read_text()
        for expected, replaced in (("deploy/charts/service", "deploy/charts/frontend"), (self.revision, "0" * 40),
                                   (git(self.environments, "rev-parse", "HEAD"), "1" * 40)):
            with self.subTest(changed=expected):
                listing.write_text(current.replace(expected, replaced, 1))

                result, _ = self.handed_over(K8S_TIMEOUT="0")

                self.assertNotEqual(result.returncode, 0)
                self.assertIn("3 of 4", result.stderr)

    def test_the_expected_chart_must_read_the_right_values(self):
        listing = self.work / "applications"
        listing.write_text(listing.read_text().replace("first-service.yaml", "other-service.yaml"))

        result, _ = self.handed_over(K8S_TIMEOUT="0")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("3 of 4", result.stderr)

    def test_an_ambiguous_application_name_is_refused_before_cluster_access(self):
        self.write("platform/other.yaml", "{}\n")
        self.write("platform/other/grafana.yaml", "{}\n")
        self.synced(more=["platform-grafana"])

        result, calls = self.handed_over(K8S_TIMEOUT="0")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("duplicate application name", result.stderr)
        self.assertEqual(calls, "")

    def test_missing_shared_values_are_refused_before_cluster_access(self):
        self.write("platform/other/cache.yaml", "{}\n")
        self.synced(more=["platform-cache"])

        result, calls = self.handed_over(K8S_TIMEOUT="0")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing shared values", result.stderr)
        self.assertEqual(calls, "")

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
