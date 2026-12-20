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

    def test_promotion_reads_the_workflow_steps(self):
        workflow = Path(__file__).resolve().parents[2] / ".github/workflows/release.yml"
        steps = [dict(name=line.split(": ", 1)[1], conclusion="success", number=i)
                 for i, line in enumerate(workflow.read_text().splitlines())
                 if line.strip().startswith(("- name: ", "- run: make "))]
        run = dict(conclusion="success", html_url="release")
        jobs = [dict(steps=steps, name="release", html_url="job")]
        self.assertEqual(promotion.check_rows(run, jobs)[1], [])
        for command in ("make verify", "make smoke", "make e2e"):
            step = next(step for step in steps if command in step["name"])
            step["conclusion"] = "failure"
            self.assertTrue(any(command in problem for problem in promotion.check_rows(run, jobs)[1]))
            step["conclusion"] = "success"
