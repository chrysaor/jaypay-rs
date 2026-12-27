import hashlib
import http.server
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import threading
import unittest


SCRIPT = pathlib.Path(__file__).resolve().parent / "promotion.py"
REPOSITORY = "example/jaypay"
CANDIDATE = "0.9.0-rc.abc1234"
COMMIT = "abc1234" + "5" * 33
OLD_CHARTS = "1" * 40
RUN_URL = "https://github.com/example/jaypay/actions/runs/7"
WORKLOADS = {"service": ["first-service", "second-service"], "frontend": ["frontend-web"]}
WARNING = "validationActions: [Warn, Audit]\n"
REFUSAL = "validationActions: [Deny, Audit]\n"

FAKE_GIT = """#!/usr/bin/env python3
import pathlib, sys, tarfile
if sys.argv[1:3] != ["archive", "--format=tar"] or sys.argv[4:] != ["deploy"]:
    sys.exit(1)
with tarfile.open(fileobj=sys.stdout.buffer, mode="w|") as archive:
    archive.add(pathlib.Path(__file__).parent.parent / "deploy", arcname="deploy")
"""

FAKE_GH = """#!/usr/bin/env python3
import json, os, sys
responses = json.load(open(os.environ["FAKE_GH_RESPONSES"]))
if sys.argv[1:3] == ["attestation", "verify"]:
    with open(os.environ["FAKE_GH_VERIFIED"], "a") as verified:
        verified.write(" ".join(sys.argv[3:]) + "\\n")
    if sys.argv[3] in responses.get("unproven", []):
        print(f"no attestations found for {sys.argv[3]}", file=sys.stderr)
        sys.exit(1)
    sys.exit(0)
if sys.argv[1:2] != ["api"] or sys.argv[2] not in responses:
    print(f"gh: HTTP 404: {sys.argv[1:]}", file=sys.stderr)
    sys.exit(1)
answer = responses[sys.argv[2]]
print(answer if isinstance(answer, str) else json.dumps(answer))
"""


def image_list(name, tag):
    return json.dumps({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": [
            {"digest": f"sha256:{hashlib.sha256(f'{name}{tag}amd64'.encode()).hexdigest()}",
             "platform": {"os": "linux", "architecture": "amd64"}},
            {"digest": f"sha256:{hashlib.sha256(f'{name}{tag}arm64'.encode()).hexdigest()}",
             "platform": {"os": "linux", "architecture": "arm64"}},
            {"digest": "sha256:" + "0" * 64, "platform": {"os": "unknown", "architecture": "unknown"}},
        ],
    }, indent=3).encode()


def chart_manifest(name, tag):
    return json.dumps({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {"mediaType": "application/vnd.cncf.helm.config.v1+json",
                   "digest": f"sha256:{hashlib.sha256(f'{name}{tag}'.encode()).hexdigest()}"},
    }).encode()


def digest_of(body):
    return "sha256:" + hashlib.sha256(body).hexdigest()


class Registry(http.server.ThreadingHTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), RegistryHandler)
        self.manifests = {}

    @property
    def address(self):
        return f"127.0.0.1:{self.server_address[1]}"


class RegistryHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.startswith("/token?"):
            return self.answer(200, json.dumps({"token": "pulled"}).encode(), "application/json")
        _, v2, owner, *repository, kind, tag = self.path.split("/")
        repository = "/".join(repository)
        if self.headers.get("Authorization") != "Bearer pulled":
            self.send_response(401)
            self.send_header("WWW-Authenticate", f'Bearer realm="http://{self.server.address}/token",'
                                                 f'service="test",scope="repository:{owner}/{repository}:pull"')
            self.end_headers()
            return
        body = self.server.manifests.get((repository.removeprefix("jaypay-rs-"), tag))
        if body is None:
            return self.answer(404, b'{"errors":[{"code":"MANIFEST_UNKNOWN"}]}', "application/json")
        self.answer(200, body, "application/vnd.oci.image.index.v1+json", digest_of(body))

    def answer(self, status, body, content_type, digest=None):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        if digest:
            self.send_header("Docker-Content-Digest", digest)
        self.end_headers()
        self.wfile.write(body)


def step(number, name, conclusion="success"):
    return {"number": number, "name": name, "conclusion": conclusion}


def job(job_id, name, steps):
    return {"id": job_id, "name": name, "html_url": f"{RUN_URL}/job/{job_id}", "steps": steps}


def passing_jobs():
    return [
        job(1, "smoke / smoke", [step(13, "Run make smoke"), step(14, "Run make e2e")]),
        job(2, "images (amd64, ubuntu-latest)", [step(7, "Run make verify"), step(9, "Run make scan-images")]),
        job(3, "images (arm64, ubuntu-24.04-arm)",
            [step(7, "Run make verify", "skipped"), step(9, "Run make scan-images")]),
        job(4, "candidate", [step(5, 'Run make push-manifest TAG="$IMAGE_TAG"'),
                             step(6, 'Run make push-charts TAG="$IMAGE_TAG"')]),
    ]


class Promotion(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = pathlib.Path(directory.name)
        self.registry = Registry()
        threading.Thread(target=self.registry.serve_forever, daemon=True).start()
        self.addCleanup(self.registry.server_close)
        self.addCleanup(self.registry.shutdown)
        for name in sum(WORKLOADS.values(), []):
            self.registry.manifests[(name, CANDIDATE)] = image_list(name, CANDIDATE)
        for chart in (*WORKLOADS, "admission-policy"):
            self.registry.manifests[(f"charts/{chart}", CANDIDATE)] = chart_manifest(chart, CANDIDATE)
        gh = self.work / "bin" / "gh"
        gh.parent.mkdir()
        gh.write_text(FAKE_GH)
        gh.chmod(gh.stat().st_mode | stat.S_IEXEC)
        git = gh.with_name("git")
        git.write_text(FAKE_GIT)
        git.chmod(git.stat().st_mode | stat.S_IEXEC)
        self.candidate = self.work / "deploy/envs/dev"
        (self.candidate / "service").mkdir(parents=True)
        (self.candidate / "service.yaml").write_text("env: {}\n")
        for name in WORKLOADS["service"]:
            (self.candidate / "service" / f"{name}.yaml").write_text("replicas: 1\n")
        self.responses = {
            f"repos/{REPOSITORY}/commits/abc1234": {"sha": COMMIT},
            f"repos/{REPOSITORY}/actions/workflows/release.yml/runs?head_sha={COMMIT}&event=push&per_page=100": {
                "workflow_runs": [
                    {"id": 6, "html_url": RUN_URL.replace("/7", "/6"), "head_branch": "release/0.9.0",
                     "created_at": "2026-12-01T08:00:00Z", "run_attempt": 1, "conclusion": "failure"},
                    {"id": 7, "html_url": RUN_URL, "head_branch": "release/0.9.0",
                     "created_at": "2026-12-01T09:00:00Z", "run_attempt": 2, "conclusion": "success"},
                ]},
            f"repos/{REPOSITORY}/actions/runs/7/jobs?per_page=100": {"jobs": passing_jobs()},
        }
        self.release(self.manifest())
        self.environments = self.work / "environments"
        for env in ("dev", "prod"):
            self.write(f"{env}/charts.yaml", f"chartRevision: {OLD_CHARTS}\n")
            self.write(f"{env}/service.yaml",
                       f"image:\n  tag: 0.8.0-rc.2c97a3a\nenv:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name={env}\n")
            self.write(f"{env}/frontend.yaml", "image:\n  tag: 0.8.0-rc.2c97a3a\n")
            self.write(f"{env}/dependency.yaml", "resources: {}\n")
            self.write(f"{env}/admission-policy.yaml", WARNING)
            self.write(f"{env}/admission-policy/pods.yaml", "unpinnedImages: []\n")
            for chart, names in WORKLOADS.items():
                for name in names:
                    self.write(f"{env}/{chart}/{name}.yaml", "replicas: 1\n")

    def manifest(self):
        return {
            "version": "0.9.0", "commit": COMMIT, "run": 7, "attempt": 2,
            "images": [{"name": name, "digest": self.digest(name),
                        "platforms": {entry["platform"]["architecture"]: entry["digest"]
                                      for entry in json.loads(image_list(name, CANDIDATE))["manifests"]
                                      if entry["platform"]["os"] == "linux"}}
                       for name in sum(WORKLOADS.values(), [])],
            "charts": [{"name": chart, "digest": digest_of(chart_manifest(chart, CANDIDATE))}
                       for chart in (*WORKLOADS, "admission-policy")],
        }

    def release(self, manifest, **changes):
        self.responses[f"repos/{REPOSITORY}/releases/tags/v0.9.0"] = {
            "draft": False, "immutable": True, "assets": [{"id": 3, "name": "release-manifest.json"}], **changes}
        self.responses[f"repos/{REPOSITORY}/releases/assets/3"] = json.dumps(manifest)

    def write(self, path, content):
        target = self.environments / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)

    def read(self, path):
        return (self.environments / path).read_text()

    def snapshot(self):
        return {str(path): path.read_text() for path in sorted(self.environments.rglob("*.yaml"))}

    def run_tool(self, *args):
        responses = self.work / "responses.json"
        responses.write_text(json.dumps(self.responses))
        env = dict(os.environ, PATH=f"{self.work / 'bin'}:{os.environ['PATH']}", FAKE_GH_RESPONSES=str(responses),
                   FAKE_GH_VERIFIED=str(self.work / "verified.txt"))
        body = self.work / "body.md"
        result = subprocess.run(
            [sys.executable, str(SCRIPT), args[0], "--registry", f"{self.registry.address}/example",
             "--repository", REPOSITORY, "--body", str(body), *args[1:]],
            capture_output=True, text=True, env=env, timeout=60)
        return result, body.read_text() if body.exists() else ""

    def deploy(self, *extra):
        return self.run_tool("deploy", *extra, str(self.environments), "dev", CANDIDATE)

    def digest(self, name):
        return digest_of(image_list(name, CANDIDATE))

    def test_deploy_pins_each_workload_by_the_digest_of_its_image_list_and_the_charts_by_the_built_commit(self):
        prod = {path: text for path, text in self.snapshot().items() if "/prod/" in path}

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/charts.yaml"), f"chartRevision: {COMMIT}\nchartVersion: {CANDIDATE}\n")
        self.assertEqual(self.read("dev/service.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests:\n"
                         f"    first-service: {self.digest('first-service')}\n"
                         f"    second-service: {self.digest('second-service')}\n"
                         "env:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name=dev\n")
        self.assertEqual(self.read("dev/frontend.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests:\n    frontend-web: {self.digest('frontend-web')}\n")
        self.assertEqual(self.read("dev/dependency.yaml"), "resources: {}\n")
        self.assertEqual({path: text for path, text in self.snapshot().items() if "/prod/" in path}, prod)

    def test_deploy_turns_the_pod_rules_of_the_environment_from_a_warning_into_a_refusal(self):
        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/admission-policy.yaml"), REFUSAL)
        self.assertEqual(self.read("prod/admission-policy.yaml"), WARNING)
        self.assertIn("refuses", body[:body.index("## Images")])

    def test_deploy_keeps_the_other_settings_of_the_admission_policy(self):
        self.write("dev/admission-policy.yaml", "other: 1\nvalidationActions:\n  - Warn\n  - Audit\nlast: 2\n")

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/admission-policy.yaml"), REFUSAL + "other: 1\nlast: 2\n")

    def test_deploy_to_an_environment_without_admission_policies_writes_the_refusal_and_says_no_policy_refuses(self):
        (self.environments / "dev" / "admission-policy.yaml").unlink()
        (self.environments / "dev" / "admission-policy" / "pods.yaml").unlink()
        (self.environments / "dev" / "admission-policy").rmdir()

        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/admission-policy.yaml"), REFUSAL)
        self.assertIn("`dev/admission-policy/`", body[body.index("## Not checked"):body.index("## Images")])

    def test_a_chart_without_a_workload_to_pin_gets_an_empty_map_of_digests(self):
        for name in WORKLOADS["service"]:
            (self.environments / "dev" / "service" / f"{name}.yaml").unlink()
            (self.candidate / "service" / f"{name}.yaml").unlink()

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/service.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests: {{}}\n"
                         "env:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name=dev\n")

    def test_deploy_twice_changes_nothing_the_second_time(self):
        self.deploy()
        first = self.snapshot()

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.snapshot(), first)

    def test_the_body_links_every_check_of_the_newest_release_run_of_the_commit(self):
        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(RUN_URL, body)
        self.assertNotIn(RUN_URL.replace("/7", "/6"), body)
        for job_id, number in ((2, 7), (2, 9), (3, 9), (1, 13), (1, 14), (4, 5)):
            self.assertIn(f"{RUN_URL}/job/{job_id}#step:{number}:1", body)
        for name in sum(WORKLOADS.values(), []):
            self.assertIn(self.digest(name), body)
        self.assertIn("linux/amd64, linux/arm64", body)
        self.assertNotIn("unknown", body)
        self.assertNotIn("Not checked", body)

    def test_a_failed_or_missing_check_heads_the_body_and_the_files_are_still_written(self):
        jobs = passing_jobs()
        jobs[2]["steps"][1]["conclusion"] = "failure"
        jobs[0]["steps"].pop()
        self.responses[f"repos/{REPOSITORY}/actions/runs/7/jobs?per_page=100"] = {"jobs": jobs}

        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(CANDIDATE, self.read("dev/service.yaml"))
        self.assertIn("2 problems", result.stderr)
        problems = body[body.index("## Not checked"):body.index("## Images")]
        self.assertIn("`make scan-images`", problems)
        self.assertIn("images (arm64, ubuntu-24.04-arm)", problems)
        self.assertIn("`make e2e`", problems)
        self.assertNotIn("`make smoke`", problems)

    def test_a_candidate_that_no_release_run_built_says_so(self):
        self.responses[f"repos/{REPOSITORY}/actions/workflows/release.yml/runs?head_sha={COMMIT}&event=push&per_page=100"] = {
            "workflow_runs": []}

        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No run of release.yml", body[body.index("## Not checked"):body.index("## Images")])

    def test_charts_given_by_hand_are_written_and_named_as_unchecked(self):
        charts = "2" * 40

        result, body = self.deploy("--chart-revision", charts)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/charts.yaml"), f"chartRevision: {charts}\n")
        self.assertIn(charts, body[body.index("## Not checked"):body.index("## Images")])

    def test_the_body_lists_each_chart_the_environment_names_by_its_version_and_digest(self):
        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        charts = body[body.index("## Charts"):body.index("## Checks")]
        for chart in (*WORKLOADS, "admission-policy"):
            self.assertIn(f"| `{self.registry.address}/example/jaypay-rs-charts/{chart}` | `{CANDIDATE}` | "
                          f"`{digest_of(chart_manifest(chart, CANDIDATE))}` |", charts)
        self.assertNotIn("Not checked", body)

    def test_a_candidate_that_published_no_chart_keeps_the_charts_by_commit_only_and_says_so(self):
        self.write("dev/charts.yaml", f"chartRevision: {OLD_CHARTS}\nchartVersion: 0.8.0-rc.2c97a3a\n")
        del self.registry.manifests[("charts/frontend", CANDIDATE)]

        result, body = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/charts.yaml"), f"chartRevision: {COMMIT}\n")
        self.assertIn(f"jaypay-rs-charts/frontend` of version `{CANDIDATE}`",
                      body[body.index("## Not checked"):body.index("## Images")])
        self.assertNotIn("## Charts", body)

    def test_charts_given_by_hand_have_no_version(self):
        result, body = self.deploy("--chart-revision", "2" * 40)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("dev/charts.yaml"), f"chartRevision: {'2' * 40}\n")
        self.assertNotIn("## Charts", body)

    def test_a_chart_revision_that_is_not_a_full_commit_changes_no_file(self):
        before = self.snapshot()

        result, _ = self.deploy("--chart-revision", "v0.9.0")

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.snapshot(), before)

    def test_legacy_layout_still_requires_the_candidate_services(self):
        self.candidate.rename(self.candidate.with_name("development"))
        (self.environments / "dev/service/first-service.yaml").unlink()
        before = self.snapshot()
        result, body = self.deploy()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("first-service", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(body, "")

    def test_deploy_refuses_a_missing_service_required_by_the_proven_candidate_on_every_attempt(self):
        service = self.read("dev/service.yaml") + "  SERVICE_IDENTITY: proven\ngatewayAccount: system:serviceaccount:gateway:dev-\n"
        self.write("dev/service.yaml", service)
        (self.candidate / "service.yaml").write_text(service)
        (self.candidate / "service/wallet-service.yaml").write_text("replicas: 1\n")
        self.registry.manifests[("wallet-service", CANDIDATE)] = image_list("wallet-service", CANDIDATE)
        before = self.snapshot()

        for attempt in range(2):
            with self.subTest(attempt=attempt):
                result, body = self.deploy()

                self.assertNotEqual(result.returncode, 0)
                self.assertIn("wallet-service", result.stderr)
                self.assertEqual(self.snapshot(), before)
                self.assertEqual(body, "")

    def test_an_image_missing_from_the_registry_changes_no_file(self):
        del self.registry.manifests[("frontend-web", CANDIDATE)]
        before = self.snapshot()

        result, body = self.deploy()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("jaypay-rs-frontend-web", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(body, "")

    def oci(self, name):
        return f"oci://{self.registry.address}/example/jaypay-rs-{name}@{self.digest(name)}"

    def verified(self):
        path = self.work / "verified.txt"
        return path.read_text().splitlines() if path.exists() else []

    def test_deploy_checks_the_provenance_of_every_digest_it_pins(self):
        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            sorted(self.verified()),
            sorted(
                f"{self.oci(name)} --repo {REPOSITORY} --signer-workflow {REPOSITORY}/.github/workflows/release.yml "
                f"--source-ref refs/heads/release/0.9.0 --source-digest {COMMIT} "
                "--predicate-type https://slsa.dev/provenance/v1"
                for name in sum(WORKLOADS.values(), [])
            ),
        )

    def test_deploy_of_an_image_without_provenance_changes_no_file(self):
        self.responses["unproven"] = [self.oci("second-service")]
        before = self.snapshot()

        result, body = self.deploy()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("jaypay-rs-second-service", result.stderr)
        self.assertIn("provenance", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(body, "")

    def test_promote_of_an_image_without_provenance_changes_no_file(self):
        self.deploy()
        self.responses["unproven"] = [self.oci("frontend-web")]
        before = self.snapshot()

        result, _ = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("jaypay-rs-frontend-web", result.stderr)
        self.assertEqual(self.snapshot(), before)

    def promote(self):
        return self.run_tool("promote", str(self.environments), "dev", "prod")

    def test_promote_copies_the_charts_the_tag_and_the_digests_of_dev_and_keeps_the_rest_of_prod(self):
        self.deploy()

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("prod/charts.yaml"), f"chartRevision: {COMMIT}\nchartVersion: {CANDIDATE}\n")
        self.assertEqual(self.read("prod/service.yaml"),
                         self.read("dev/service.yaml").replace("name=dev", "name=prod"))
        self.assertEqual(self.read("prod/frontend.yaml"), self.read("dev/frontend.yaml"))
        self.assertEqual(self.read("prod/admission-policy.yaml"), REFUSAL)
        self.assertIn(f"{RUN_URL}/job/2#step:9:1", body)
        self.assertNotIn("Not checked", body)

    def refused_promotion(self):
        self.deploy()
        before = self.snapshot()
        (self.work / "body.md").unlink(missing_ok=True)

        result, body = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("v0.9.0", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(body, "")
        return result.stderr

    def test_promote_of_a_candidate_that_was_not_released_changes_no_file(self):
        del self.responses[f"repos/{REPOSITORY}/releases/tags/v0.9.0"]

        self.refused_promotion()

    def test_promote_of_a_release_that_can_still_change_changes_no_file(self):
        for changes in ({"draft": True}, {"immutable": False}, {"assets": []}):
            with self.subTest(changes=changes):
                self.release(self.manifest(), **changes)

                self.refused_promotion()

    def test_promote_of_an_image_or_a_chart_that_was_not_released_changes_no_file(self):
        for kind, name in (("images", "second-service"), ("charts", "admission-policy")):
            with self.subTest(kind=kind):
                manifest = self.manifest()
                next(entry for entry in manifest[kind] if entry["name"] == name)["digest"] = "sha256:" + "e" * 64
                self.release(manifest)

                self.assertIn(name, self.refused_promotion())

    def test_promote_of_charts_from_another_commit_than_the_release_changes_no_file(self):
        self.deploy("--chart-revision", "2" * 40)
        before = self.snapshot()

        result, _ = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("2" * 40, result.stderr)
        self.assertEqual(self.snapshot(), before)

    def test_promote_of_a_version_that_was_released_from_another_commit_changes_no_file(self):
        self.release({**self.manifest(), "commit": "f" * 40})

        self.refused_promotion()

    def test_promote_names_a_tag_that_now_points_at_another_image_list(self):
        self.deploy()
        self.registry.manifests[("second-service", CANDIDATE)] = image_list("second-service", "rebuilt")

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(self.digest("second-service"), self.read("prod/service.yaml"))
        problems = body[body.index("## Not checked"):body.index("## Images")]
        self.assertIn("jaypay-rs-second-service", problems)
        self.assertIn(digest_of(image_list("second-service", "rebuilt")), problems)

    def test_promote_from_an_environment_without_a_chart_version_writes_none(self):
        del self.registry.manifests[("charts/service", CANDIDATE)]
        self.deploy()
        self.write("prod/charts.yaml", f"chartRevision: {OLD_CHARTS}\nchartVersion: 0.8.0-rc.2c97a3a\n")

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("prod/charts.yaml"), f"chartRevision: {COMMIT}\n")
        self.assertIn("reads its charts by commit only", body[body.index("## Not checked"):body.index("## Images")])

    def test_promote_of_a_chart_version_that_the_registry_lost_changes_no_file(self):
        self.deploy()
        del self.registry.manifests[("charts/service", CANDIDATE)]
        before = self.snapshot()

        result, _ = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("jaypay-rs-charts/service", result.stderr)
        self.assertEqual(self.snapshot(), before)

    def test_promote_from_an_environment_pinned_by_tag_only_changes_no_file(self):
        before = self.snapshot()

        result, _ = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dev/service.yaml", result.stderr)
        self.assertEqual(self.snapshot(), before)


if __name__ == "__main__":
    unittest.main()
