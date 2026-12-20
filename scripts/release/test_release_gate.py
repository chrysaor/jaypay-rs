import re
import unittest
from pathlib import Path
from unittest.mock import Mock

import promotion
import release_gate


class ReleaseGate(unittest.TestCase):
    def setUp(self):
        self.branch = "release/0.24.0"
        self.sha = "a" * 40
        self.run = dict(id=12, html_url="https://example.org/runs/12", run_attempt=1, head_sha=self.sha, head_branch=self.branch, event="push",
                        status="completed", conclusion="success")
        self.api = Mock()

    def check(self, runs, jobs=("checks", "frontend", "backend", "selftest")):
        self.api.side_effect = [
            {"workflow_runs": runs},
            {"jobs": [{"name": name, "conclusion": "success"} for name in jobs]},
        ]
        return release_gate.passed(self.api, "ci.yml", self.branch, self.sha)

    def test_only_the_push_for_this_branch_and_commit_counts(self):
        self.assertTrue(self.check([self.run]))
        path = self.api.call_args_list[0].args[0]
        self.assertIn("actions/workflows/ci.yml/runs?", path)
        self.assertIn("head_sha=" + self.sha, path)
        self.assertIn("branch=release%2F0.24.0", path)
        self.assertIn("event=push", path)
        for change in ({"head_sha": "b" * 40}, {"head_branch": "develop"}, {"event": "pull_request"}):
            with self.subTest(change=change), self.assertRaises(release_gate.GateError):
                self.check([{**self.run, **change}])

    def test_an_old_success_cannot_hide_a_failed_or_running_push(self):
        self.assertFalse(self.check([]))
        self.assertFalse(self.check([{**self.run, "status": "in_progress", "conclusion": None}]))
        for result in ("skipped", "cancelled", "failure", "timed_out", "neutral", None):
            with self.subTest(result=result), self.assertRaises(release_gate.GateError):
                self.check([{**self.run, "conclusion": result}])

    def test_a_missing_check_or_skipped_npm_job_cannot_publish(self):
        with self.assertRaises(release_gate.GateError):
            self.check([self.run], ["checks", "backend", "selftest"])
        self.api.side_effect = [
            {"workflow_runs": [self.run]},
            {"jobs": [{"name": "security", "conclusion": "success"}, {"name": "npm", "conclusion": "skipped"}]},
        ]
        with self.assertRaises(release_gate.GateError):
            release_gate.passed(self.api, "security.yml", self.branch, self.sha)

    def test_timeout_and_api_failure_stop_the_gate(self):
        sleep = Mock()
        with self.assertRaises(release_gate.GateError):
            release_gate.wait(lambda path: {"workflow_runs": []}, self.branch, self.sha, sleep, attempts=2)
        sleep.assert_called_once()
        with self.assertRaises(OSError):
            release_gate.wait(Mock(side_effect=OSError()), self.branch, self.sha, sleep)

    def test_waits_for_both_workflows(self):
        def read(path):
            if "runs?" in path:
                return {"workflow_runs": [self.run]}
            return {"jobs": [{"name": name, "conclusion": "success"}
                             for name in ("checks", "frontend", "backend", "selftest", "security", "npm")]}

        api = Mock(side_effect=read)
        release_gate.wait(api, self.branch, self.sha, Mock(), attempts=1)
        self.assertEqual(api.call_count, 4)

    def test_two_pushes_of_the_same_commit_are_ambiguous(self):
        with self.assertRaises(release_gate.GateError):
            self.check([self.run, {**self.run, "id": 11, "conclusion": "failure"}])
        self.assertIn("per_page=2", self.api.call_args.args[0])


class ReleaseWorkflow(unittest.TestCase):
    def setUp(self):
        workflow = Path(__file__).resolve().parents[2] / ".github/workflows/release.yml"
        self.workflow = workflow.read_text()
        parts = re.split(r"(?m)^  ([\w-]+):\n", self.workflow.split("\njobs:\n", 1)[1])
        self.jobs = dict(zip(parts[1::2], parts[2::2]))

    def test_build_and_scan_have_only_read_access(self):
        images = self.jobs["images"]
        self.assertIn("make images", images)
        self.assertIn("make scan-images", images)
        self.assertIn("uses: ./.github/actions/smoke", images)
        self.assertRegex(images, r"(?m)^    permissions:\n      contents: read$")
        self.assertNotRegex(images, r"\bwrite\b|\bsecrets\b|docker login|make push")

    def test_only_a_separate_job_pushes_the_scanned_images(self):
        publishers = [job for job in self.jobs.values() if "make push " in job]
        self.assertEqual(len(publishers), 1)
        publish = publishers[0]
        self.assertRegex(publish, r"(?m)^    needs: .*\bimages\b")
        self.assertIn("packages: write", publish)
        self.assertNotRegex(publish, r"make (images|scan-images|verify)|docker build|actions/smoke|issues: write")

    def test_the_inventory_precedes_the_scan_and_only_tested_images_are_saved(self):
        images = self.jobs["images"]
        order = ["run: make images", "make -s image-fingerprint", "run: make scan-images",
                 "uses: ./.github/actions/smoke", "run: make save-images", "uses: actions/upload-artifact@"]
        positions = [images.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertIn("FINGERPRINT: ${{ steps.inventory.outputs[matrix.arch] }}", images)
        self.assertIn("if-no-files-found: error", images)

    def test_publication_requires_the_exact_archive_and_inventory_for_each_platform(self):
        images = self.jobs["images"]
        publish = self.jobs["publish"]
        for arch in ("amd64", "arm64"):
            self.assertIn(arch + "-id: ${{ matrix.arch == '" + arch + "' && steps.upload.outputs.artifact-id", images)
            self.assertIn(arch + "-fingerprint: ${{ steps.inventory.outputs." + arch + " }}", images)
        self.assertIn("ARTIFACT_ID: ${{ needs.images.outputs[format('{0}-id', matrix.arch)] }}", publish)
        self.assertIn("FINGERPRINT: ${{ needs.images.outputs[format('{0}-fingerprint', matrix.arch)] }}", publish)
        self.assertIn("artifact-ids: ${{ env.ARTIFACT_ID }}", publish)
        self.assertIn("digest-mismatch: error", publish)
        order = ["uses: actions/download-artifact@", "make load-images", "docker login", "make push "]
        positions = [publish.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertRegex(self.jobs["candidate"], r"(?m)^    needs: .*\bpublish\b")

    def test_reporting_a_failed_scan_cannot_publish_images(self):
        reporters = [job for job in self.jobs.values() if "security_notice.py scan-failed" in job]
        self.assertEqual(len(reporters), 1)
        report = reporters[0]
        self.assertRegex(report, r"(?m)^    needs: .*\bimages\b")
        self.assertIn("issues: write", report)
        self.assertIn("SECURITY_ALERTS_WEBHOOK_URL", report)
        self.assertNotRegex(report, r"packages: write|make images|make push|docker login")

    def test_promotion_reads_the_workflow_steps(self):
        steps = [dict(name=line.split(": ", 1)[1], conclusion="success", number=i)
                 for i, line in enumerate(self.workflow.splitlines())
                 if line.strip().startswith(("- name: ", "- run: make "))]
        run = dict(conclusion="success", html_url="release")
        jobs = [dict(steps=steps, name="release", html_url="job")]
        self.assertEqual(promotion.check_rows(run, jobs)[1], [])
        for command in ("make verify", "make smoke", "make e2e"):
            step = next(step for step in steps if command in step["name"])
            step["conclusion"] = "failure"
            self.assertTrue(any(command in problem for problem in promotion.check_rows(run, jobs)[1]))
            step["conclusion"] = "success"
