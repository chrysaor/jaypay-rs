import hashlib
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch

import smoke_source

WORKFLOWS = Path(__file__).resolve().parents[2] / ".github" / "workflows"
NOW = datetime(2026, 12, 29, 10, tzinfo=timezone.utc)
KEY = hashlib.sha256(b"dependency inputs").hexdigest()
SHA = "a" * 40


def timestamp(hours):
    return (NOW + timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")


def producer(run_id=10, age=1):
    run = dict(id=run_id, workflow_id=7, path=".github/workflows/smoke.yml", event="push",
               head_sha=SHA, head_branch="main", status="completed", conclusion="success",
               run_attempt=1, repository={"id": 5}, head_repository={"id": 5}, created_at=timestamp(-age))
    origin = dict(id=run_id, repository_id=5, head_repository_id=5, head_sha=SHA, head_branch="main")
    artifact = dict(id=run_id + 100, name=f"smoke-deps-{KEY}-{run_id}-1", digest=f"sha256:{KEY}",
                    expired=False, expires_at=timestamp(8), workflow_run=origin)
    return run, artifact


def select(runs, artifacts, key=KEY):
    return smoke_source.select(runs, artifacts, key, NOW, 5, 7, lambda sha: sha == SHA)


class SmokeSource(unittest.TestCase):
    def test_newest_eligible_run_is_independent_of_order_and_incomplete_uploads(self):
        first, a = producer(10)
        second, b = producer(11)
        pending, c = producer(12, age=0.5)
        pending.update(status="in_progress", conclusion=None)
        older, d = producer(13, age=2)
        for runs in ([first, second, pending, older], [older, pending, second, first]):
            self.assertEqual(select(runs, [c, d, b, a]), (11, 111))
            self.assertEqual(select(runs, [a, c]), (10, 110))

    def test_a_foreign_or_stale_producer_cannot_authorize_use(self):
        run, artifact = producer()
        for change in (dict(id=20), dict(workflow_id=8), dict(path=".github/workflows/release.yml"),
                       dict(event="workflow_dispatch"), dict(event="pull_request"), dict(event="workflow_call"),
                       dict(status="in_progress"), dict(conclusion="failure"), dict(run_attempt=2),
                       dict(head_branch="release/example"), dict(head_repository={"id": 9}),
                       dict(repository={"id": 9}), dict(created_at=timestamp(-24)), dict(created_at=timestamp(1))):
            with self.subTest(change=change):
                self.assertIsNone(select([run | change], [artifact]))

    def test_matching_sha_in_both_records_still_needs_to_be_an_ancestor(self):
        run, artifact = producer()
        run["head_sha"] = artifact["workflow_run"]["head_sha"] = "b" * 40
        self.assertIsNone(select([run], [artifact]))

    def test_artifact_requires_one_complete_unexpired_record_for_the_exact_input(self):
        run, artifact = producer()
        self.assertIsNone(select([run], []))
        self.assertIsNone(select([run], [artifact, artifact | dict(id=111)]))
        self.assertIsNone(select([run], [artifact], hashlib.sha256(b"new toolchain").hexdigest()))
        for change in (dict(name=artifact["name"] + "-extra"), dict(digest=None), dict(digest="sha256:bad"),
                       dict(expired=True), dict(expires_at=timestamp(0))):
            with self.subTest(change=change):
                self.assertIsNone(select([run], [artifact | change]))

    def test_artifact_origin_must_agree_with_the_run(self):
        run, artifact = producer()
        for change in (dict(id=11), dict(repository_id=6), dict(head_repository_id=6),
                       dict(head_sha="c" * 40), dict(head_branch="other")):
            with self.subTest(change=change):
                mismatch = artifact | dict(workflow_run=artifact["workflow_run"] | change)
                self.assertIsNone(select([run], [mismatch]))

    def test_lookup_rechecks_the_attempt_and_artifact_list_before_download(self):
        run, artifact = producer()
        listing = dict(total_count=1, artifacts=[artifact])
        cases = [(run, listing, (10, 110)),
                 (run | dict(run_attempt=2), listing, None),
                 (run, listing | dict(total_count=2), None),
                 (run, dict(total_count=1, artifacts=[artifact | dict(id=111)]), None)]
        for latest, current, expected in cases:
            responses = [dict(id=7, path=run["path"]), dict(workflow_runs=[run]), listing, current, latest]
            with self.subTest(latest=latest, current=current), patch.object(smoke_source, "api", side_effect=responses), \
                    patch.object(smoke_source, "ancestor", return_value=True), patch.object(smoke_source, "datetime", wraps=datetime) as clock, \
                    patch.dict(smoke_source.os.environ, KEY=KEY, GITHUB_REPOSITORY_ID="5"):
                clock.now.return_value = NOW
                self.assertEqual(smoke_source.lookup(), expected)


class SmokeWorkflow(unittest.TestCase):
    def test_smoke_window_reserves_an_hour_for_the_last_job(self):
        import subprocess
        import tempfile
        import textwrap
        smoke = (WORKFLOWS / "smoke.yml").read_text()
        enable = smoke.split("      - id: enable")[1].split("      - uses:")[0]
        script = textwrap.dedent(enable.split("run: |")[1])
        self.assertIn("timeout-minutes: 60", smoke)
        self.assertIn("START: ${{ vars.SMOKE_DEPENDENCY_CACHE }}", enable)
        for value, active in [("", False), ("true", False), ("+1", False), ("0000000008", False),
                              ("1800000001", False), ("1800000000", True), ("1799917201", True),
                              ("1799917200", False), ("1799913600", False)]:
            with self.subTest(value=value), tempfile.TemporaryDirectory() as temp:
                output = Path(temp) / "outputs"
                output.touch()
                subprocess.run(["bash", "-eu", "-c", "date() { echo 1800000000; }\n" + script],
                               env={"START": value, "GITHUB_OUTPUT": str(output)}, check=True)
                self.assertEqual(output.read_text().strip(), "enabled=true" if active else "")

    def test_cache_requires_opt_in_on_the_first_main_push_attempt(self):
        smoke = (WORKFLOWS / "smoke.yml").read_text()
        enable, = (step for step in smoke.split("\n      - ") if "vars.SMOKE_DEPENDENCY_CACHE" in step)
        self.assertNotIn("||", enable)
        for guard in ("vars.SMOKE_DEPENDENCY_CACHE != ''", "github.event_name == 'push'",
                      "github.ref == 'refs/heads/main'", "github.repository == 'chrysaor/jaypay-rs'",
                      "github.run_attempt == 1", "runner.arch == 'X64'", "github.workflow_ref =="):
            self.assertIn(guard, enable)
        self.assertNotIn(": write", smoke)
        self.assertNotIn("actions/cache@", smoke)
        self.assertNotIn("cancel-in-progress: true", smoke)

    def test_only_lookup_receives_gh_token_and_only_cold_success_can_publish(self):
        smoke = (WORKFLOWS / "smoke.yml").read_text()
        steps = smoke.split("\n      - ")
        lookup, = (step for step in steps if "GH_TOKEN:" in step)
        self.assertIn("smoke_source.py", lookup)
        self.assertIn("persist-credentials: false", smoke)
        download, = (step for step in steps if "actions/download-artifact@" in step)
        self.assertIn("artifact-ids:", download)
        self.assertIn("digest-mismatch: error", download)
        upload, = (step for step in steps if "actions/upload-artifact@" in step)
        export, = (step for step in steps if "id: export" in step)
        self.assertLess(smoke.index("uses: ./.github/actions/smoke"), smoke.index(export))
        self.assertLess(smoke.index(export), smoke.index(upload))
        self.assertIn("success() && steps.build.outputs.cold == 'true'", export)
        self.assertIn("steps.export.outcome == 'success'", upload)
        self.assertIn("retention-days: 1", upload)
        self.assertNotIn("always()", upload)

    def test_the_rehearsal_builds_for_itself_hides_no_failure_and_always_removes_its_stack(self):
        smoke, found, rehearsal = (WORKFLOWS / "smoke.yml").read_text().partition("\n  rehearsal:\n")
        self.assertTrue(found)
        self.assertNotIn("compose-rehearsal", smoke)
        steps = rehearsal.split("\n      - ")
        self.assertEqual(len([step for step in steps if "run: make images" in step]), 1)
        self.assertEqual(len([step for step in steps if step == "run: make compose-rehearsal"]), 1)
        removal, = (step for step in steps if "make compose-rehearsal-down" in step)
        self.assertIn("if: always()", removal)
        for term in ("continue-on-error", "SMOKE_", "GH_TOKEN", "needs:"):
            self.assertNotIn(term, rehearsal)

    def test_unavailable_tool_identity_uses_the_existing_build_and_never_hides_a_compile_failure(self):
        steps = (WORKFLOWS / "smoke.yml").read_text().partition("\n  rehearsal:\n")[0].split("\n      - ")
        prepare, = (step for step in steps if "id: prepare" in step)
        self.assertIn("steps.enable.outputs.enabled == 'true'", prepare)
        original, = (step for step in steps if "run: make images" in step)
        self.assertIn("steps.prepare.outputs.key == ''", original)
        cached, = (step for step in steps if "id: build" in step)
        self.assertIn("steps.prepare.outputs.key != ''", cached)
        smoke, = (step for step in steps if "uses: ./.github/actions/smoke" in step)
        for step in (original, cached, smoke):
            self.assertNotIn("continue-on-error: true", step)

    def test_release_has_no_smoke_cache(self):
        release = (WORKFLOWS / "release.yml").read_text()
        for term in ("SMOKE_DEPENDENCY_CACHE", "smoke-deps-", "smoke_source.py"):
            self.assertNotIn(term, release)


if __name__ == "__main__":
    unittest.main()
