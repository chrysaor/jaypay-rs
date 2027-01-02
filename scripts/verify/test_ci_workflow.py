import os
import tempfile
import unittest

import ci_workflow

WORKFLOW = """jobs:
  changes:
    env:
      BACKEND_BASE: ${{ github.event_name == 'pull_request' && !startsWith(github.base_ref, 'release/') && format('origin/{0}', github.base_ref) || '' }}
    steps:
      - with:
          filters: |
            selftest_inside:
              - 'backend/Cargo.toml'
              - 'backend/services/one/**'
  backend-tests:
    needs: changes
    strategy:
      matrix:
        include:
          - part: one
            packages: one
          - part: two
            packages: two three
          - part: rest
            exclude: one two three
    env:
      VERIFY_BACKEND_AFFECTED: ${{ needs.changes.outputs.backend }}
  selftest-shares:
    strategy:
      matrix:
        share: [1, 2, 3]
    env:
      SELFTEST_SHARE: ${{ matrix.share }}/3
  backend:
    needs: [changes, backend-tests, knowledge]
    if: always()
    steps:
      - env:
          KNOWLEDGE: ${{ needs.knowledge.result }}
        run: |
          test "$KNOWLEDGE" = success
  frontend:
    needs: changes
    steps:
      - run: make verify STEPS=frontend
  knowledge:
    runs-on: ubuntu-latest
    steps:
      - run: make knowledge
"""

SELFTEST = 'perl -pi -e s/a/b/ "$dir/backend/Cargo.toml"\nrm -r "$dir/backend/services/one"\nmkdir "$repo/backend/services/planted-service"\n'


def repository(workflow=WORKFLOW, selftest=SELFTEST, packages=("one", "two", "three", "four")):
    root = tempfile.mkdtemp()
    os.makedirs(os.path.join(root, ".github", "workflows"))
    os.makedirs(os.path.join(root, "scripts", "verify"))
    with open(os.path.join(root, ".github", "workflows", "ci.yml"), "w", encoding="utf-8") as file:
        file.write(workflow)
    with open(os.path.join(root, "scripts", "verify", "verify-selftest.sh"), "w", encoding="utf-8") as file:
        file.write(selftest)
    for package in packages:
        folder = os.path.join(root, "backend", "services", package)
        os.makedirs(folder)
        with open(os.path.join(folder, "Cargo.toml"), "w", encoding="utf-8") as file:
            file.write(f'[package]\nname = "{package}"\n')
    return root


class CiWorkflowTest(unittest.TestCase):
    def test_parts_that_cover_the_workspace_once_and_a_filter_that_names_what_the_selftest_reads_pass(self):
        self.assertEqual(ci_workflow.problems(repository()), [])

    def test_a_package_left_out_of_the_excluded_list_is_tested_twice(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("exclude: one two three", "exclude: one two")))
        self.assertEqual(found, ["three is tested in a part of its own and again in the part that excludes the others"])

    def test_a_package_excluded_without_a_part_is_tested_nowhere(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("packages: two three", "packages: two")))
        self.assertEqual(found, ["three is excluded from the last part and tested in no part"])

    def test_a_package_in_three_shares_is_tested_once(self):
        shared = WORKFLOW.replace(
            "          - part: one\n            packages: one\n",
            "".join(f"          - part: one\n            packages: one\n            share: {share}/3\n" for share in (1, 2, 3)),
        )
        self.assertEqual(ci_workflow.problems(repository(shared)), [])

    def test_a_package_in_ten_shares_is_tested_once(self):
        shared = WORKFLOW.replace(
            "          - part: one\n            packages: one\n",
            "".join(f"          - part: one\n            packages: one\n            share: {share}/10\n" for share in range(1, 11)),
        )
        self.assertEqual(ci_workflow.problems(repository(shared)), [])

    def test_a_package_missing_a_share_is_named(self):
        shared = WORKFLOW.replace(
            "          - part: one\n            packages: one\n",
            "".join(f"          - part: one\n            packages: one\n            share: {share}/3\n" for share in (1, 3)),
        )
        self.assertEqual(
            ci_workflow.problems(repository(shared)),
            ["one is tested in the shares 1/3, 3/3, not in 1/3 to 3/3"],
        )

    def test_a_package_in_one_share_twice_is_named(self):
        shared = WORKFLOW.replace(
            "          - part: one\n            packages: one\n",
            "".join(f"          - part: one\n            packages: one\n            share: {share}\n" for share in ("1/2", "2/2", "2/2")),
        )
        self.assertEqual(
            ci_workflow.problems(repository(shared)),
            ["one is tested in the shares 1/2, 2/2, 2/2, not in 1/2 to 2/2"],
        )

    def test_a_share_of_more_than_one_package_is_named(self):
        shared = WORKFLOW.replace(
            "          - part: two\n            packages: two three\n",
            "".join(f"          - part: two\n            packages: two three\n            share: {share}/2\n" for share in (1, 2)),
        )
        self.assertEqual(
            ci_workflow.problems(repository(shared)),
            ["the part two splits two three into shares, and a share names one package"],
        )

    def test_a_package_in_two_parts_is_named(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("packages: two three", "packages: one two three")))
        self.assertEqual(found, ["one is tested in two parts"])

    def test_a_part_names_a_package_the_workspace_does_not_hold(self):
        found = ci_workflow.problems(repository(packages=("one", "two")))
        self.assertEqual(found, ["three is no package of the workspace"])

    def test_a_file_the_selftest_reads_must_be_in_the_filter(self):
        found = ci_workflow.problems(repository(selftest=SELFTEST + 'cat "$dir/frontend/package-lock.json"\n'))
        self.assertEqual(
            found, ["verify-selftest.sh reads frontend/package-lock.json, which the filter selftest_inside does not name"]
        )

    def test_a_workflow_without_parts_or_filter_fails(self):
        found = ci_workflow.problems(repository("jobs: {}\n"))
        self.assertEqual(
            found,
            [
                "ci.yml names no parts of the backend tests",
                "ci.yml has no filter selftest_inside",
                "ci.yml names no shares of the self-test",
                "ci.yml has no job backend-tests",
                "ci.yml has no job frontend",
                "ci.yml has no job knowledge",
                "the job changes must name a BACKEND_BASE only for a pull request that is not for a release branch, so main tests every crate",
                "the job backend-tests does not take the affected crates from the job changes",
            ],
        )

    def test_backend_scope_cannot_skip_the_knowledge_workspace(self):
        moved = WORKFLOW.split("  knowledge:", 1)[0].replace(
            "  selftest-shares:",
            "    steps:\n      - run: make knowledge\n        if: matrix.part == 'rest' && steps.scope.outputs.work == 'true'\n  selftest-shares:",
        )
        self.assertIn("ci.yml has no job knowledge", ci_workflow.gate_problems(moved))

    def test_the_knowledge_job_must_run_independently_and_report_failure(self):
        for condition in ("if: github.event_name == 'push'", "needs: backend", "continue-on-error: true", "if : false"):
            with self.subTest(condition=condition):
                workflow = WORKFLOW.replace("  knowledge:\n", f"  knowledge:\n    {condition}\n")
                self.assertIn("knowledge", " ".join(ci_workflow.gate_problems(workflow)))

    def test_the_release_summary_requires_knowledge_success(self):
        for field in (", knowledge]", "          KNOWLEDGE: ${{ needs.knowledge.result }}", 'test "$KNOWLEDGE" = success'):
            with self.subTest(field=field):
                workflow = WORKFLOW.replace(field, "]" if field.startswith(",") else "")
                self.assertIn("knowledge", " ".join(ci_workflow.gate_problems(workflow)))

    def test_the_knowledge_step_must_run_and_report_failure(self):
        for step in (
            "- run: echo skipped",
            "- run: make knowledge\n        continue-on-error : true",
            "- run: make knowledge || true",
            "- run: make knowledge\n        if: github.event_name == 'push'",
            "- if: github.event_name == 'push'\n        run: make knowledge",
            "- run: make knowledge\n        continue-on-error: true",
        ):
            with self.subTest(step=step):
                workflow = WORKFLOW.replace("- run: make knowledge", step)
                self.assertIn("knowledge", " ".join(ci_workflow.gate_problems(workflow)))

    def test_a_share_of_the_selftest_that_no_job_runs_is_named(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("share: [1, 2, 3]", "share: [1, 2]")))
        self.assertEqual(found, ["ci.yml runs the shares 1, 2 of the self-test, not 1 to 3"])

    def test_a_test_job_that_runs_only_for_some_changes_is_named(self):
        gated = WORKFLOW.replace(
            "  backend-tests:\n    needs: changes\n", "  backend-tests:\n    needs: changes\n    if: needs.changes.outputs.backend == 'true'\n"
        ).replace("  frontend:\n    needs: changes\n", "  frontend:\n    needs: changes\n    if: needs.changes.outputs.frontend == 'true'\n")
        found = ci_workflow.problems(repository(gated))
        self.assertEqual(
            found,
            [
                "the job backend-tests runs only for some changes, and every pull request reports it",
                "the job frontend runs only for some changes, and every pull request reports it",
            ],
        )

    def test_a_push_that_would_test_only_the_affected_crates_is_named(self):
        for old, new in (("github.event_name == 'pull_request' && ", ""), ("!startsWith(github.base_ref, 'release/') && ", "")):
            found = ci_workflow.problems(repository(WORKFLOW.replace(old, new)))
            self.assertEqual(
                found,
                ["the job changes must name a BACKEND_BASE only for a pull request that is not for a release branch, so main tests every crate"],
            )

    def test_backend_tests_that_do_not_take_the_affected_crates_are_named(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("needs.changes.outputs.backend", "needs.changes.outputs.selftest")))
        self.assertEqual(found, ["the job backend-tests does not take the affected crates from the job changes"])

    def test_a_workflow_without_a_test_job_names_it(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("  frontend:\n", "  web:\n")))
        self.assertEqual(found, ["ci.yml has no job frontend"])


if __name__ == "__main__":
    unittest.main()
