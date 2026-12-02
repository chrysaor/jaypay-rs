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

import service_images

SCRIPT = pathlib.Path(__file__).resolve().parent / "promotion.py"
REPOSITORY = "example/jaypay"
CANDIDATE = "0.9.0-rc.abc1234"
COMMIT = "abc1234" + "5" * 33
OLD_CHARTS = "1" * 40
RUN_URL = "https://github.com/example/jaypay/actions/runs/7"
WORKLOADS = {"spring-service": ["first-service", "second-service"], "frontend": ["frontend-web"]}
PULLED = service_images.pulled(SCRIPT.parents[1])

FAKE_GH = """#!/usr/bin/env python3
import json, os, sys
responses = json.load(open(os.environ["FAKE_GH_RESPONSES"]))
if sys.argv[1:2] != ["api"] or sys.argv[2] not in responses:
    print(f"gh: HTTP 404: {sys.argv[1:]}", file=sys.stderr)
    sys.exit(1)
print(json.dumps(responses[sys.argv[2]]))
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
        _, v2, owner, repository, kind, tag = self.path.split("/")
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
        job(4, "candidate", [step(5, 'Run make push-manifest TAG="$IMAGE_TAG"')]),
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
        gh = self.work / "bin" / "gh"
        gh.parent.mkdir()
        gh.write_text(FAKE_GH)
        gh.chmod(gh.stat().st_mode | stat.S_IEXEC)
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
        self.environments = self.work / "environments"
        for env in ("staging", "production"):
            self.write(f"{env}/charts.yaml", f"chartRevision: {OLD_CHARTS}\n")
            self.write(f"{env}/spring-service.yaml",
                       f"image:\n  tag: 0.8.0-rc.2c97a3a\nenv:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name={env}\n")
            self.write(f"{env}/frontend.yaml", "image:\n  tag: 0.8.0-rc.2c97a3a\n")
            self.write(f"{env}/dependency.yaml", "resources: {}\n")
            for chart, names in WORKLOADS.items():
                for name in names:
                    self.write(f"{env}/{chart}/{name}.yaml", "replicas: 1\n")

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
        env = dict(os.environ, PATH=f"{self.work / 'bin'}:{os.environ['PATH']}", FAKE_GH_RESPONSES=str(responses))
        body = self.work / "body.md"
        result = subprocess.run(
            [sys.executable, str(SCRIPT), args[0], "--registry", f"{self.registry.address}/example",
             "--repository", REPOSITORY, "--body", str(body), *args[1:]],
            capture_output=True, text=True, env=env, timeout=60)
        return result, body.read_text() if body.exists() else ""

    def deploy(self, *extra):
        return self.run_tool("deploy", *extra, str(self.environments), "staging", CANDIDATE)

    def digest(self, name):
        return digest_of(image_list(name, CANDIDATE))

    def test_deploy_pins_each_workload_by_the_digest_of_its_image_list_and_the_charts_by_the_built_commit(self):
        production = {path: text for path, text in self.snapshot().items() if "/production/" in path}

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("staging/charts.yaml"), f"chartRevision: {COMMIT}\n")
        self.assertEqual(self.read("staging/spring-service.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests:\n"
                         f"    first-service: {self.digest('first-service')}\n"
                         f"    second-service: {self.digest('second-service')}\n"
                         "env:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name=staging\n")
        self.assertEqual(self.read("staging/frontend.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests:\n    frontend-web: {self.digest('frontend-web')}\n")
        self.assertEqual(self.read("staging/dependency.yaml"), "resources: {}\n")
        self.assertEqual({path: text for path, text in self.snapshot().items() if "/production/" in path}, production)

    def test_a_workload_that_runs_a_released_image_of_service_images_yaml_is_left_out(self):
        if not PULLED:
            self.skipTest("infra/docker/service-images.yaml pulls no image")
        for env in ("staging", "production"):
            self.write(f"{env}/spring-service/{PULLED[0]}.yaml", "replicas: 1\n")
        self.deploy()

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn(PULLED[0], self.read("staging/spring-service.yaml"))
        self.assertNotIn(PULLED[0], self.read("production/spring-service.yaml"))
        self.assertNotIn(PULLED[0], body)

    def test_a_chart_without_a_workload_to_pin_gets_an_empty_map_of_digests(self):
        for name in WORKLOADS["spring-service"]:
            (self.environments / "staging" / "spring-service" / f"{name}.yaml").unlink()

        result, _ = self.deploy()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("staging/spring-service.yaml"),
                         f"image:\n  tag: {CANDIDATE}\n  digests: {{}}\n"
                         "env:\n  OTEL_RESOURCE_ATTRIBUTES: deployment.environment.name=staging\n")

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
        self.assertIn(CANDIDATE, self.read("staging/spring-service.yaml"))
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
        self.assertEqual(self.read("staging/charts.yaml"), f"chartRevision: {charts}\n")
        self.assertIn(charts, body[body.index("## Not checked"):body.index("## Images")])

    def test_a_chart_revision_that_is_not_a_full_commit_changes_no_file(self):
        before = self.snapshot()

        result, _ = self.deploy("--chart-revision", "v0.9.0")

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.snapshot(), before)

    def test_an_image_missing_from_the_registry_changes_no_file(self):
        del self.registry.manifests[("frontend-web", CANDIDATE)]
        before = self.snapshot()

        result, body = self.deploy()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("jaypay-rs-frontend-web", result.stderr)
        self.assertEqual(self.snapshot(), before)
        self.assertEqual(body, "")

    def promote(self):
        return self.run_tool("promote", str(self.environments), "staging", "production")

    def test_promote_copies_the_charts_the_tag_and_the_digests_of_staging_and_keeps_the_rest_of_production(self):
        self.deploy()

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.read("production/charts.yaml"), f"chartRevision: {COMMIT}\n")
        self.assertEqual(self.read("production/spring-service.yaml"),
                         self.read("staging/spring-service.yaml").replace("name=staging", "name=production"))
        self.assertEqual(self.read("production/frontend.yaml"), self.read("staging/frontend.yaml"))
        self.assertIn(f"{RUN_URL}/job/2#step:9:1", body)
        self.assertNotIn("Not checked", body)

    def test_promote_names_a_tag_that_now_points_at_another_image_list(self):
        self.deploy()
        self.registry.manifests[("second-service", CANDIDATE)] = image_list("second-service", "rebuilt")

        result, body = self.promote()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(self.digest("second-service"), self.read("production/spring-service.yaml"))
        problems = body[body.index("## Not checked"):body.index("## Images")]
        self.assertIn("jaypay-rs-second-service", problems)
        self.assertIn(digest_of(image_list("second-service", "rebuilt")), problems)

    def test_promote_from_an_environment_pinned_by_tag_only_changes_no_file(self):
        before = self.snapshot()

        result, _ = self.promote()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("staging/spring-service.yaml", result.stderr)
        self.assertEqual(self.snapshot(), before)


if __name__ == "__main__":
    unittest.main()
