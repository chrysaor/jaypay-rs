import os
import tempfile
import unittest

import security_workflow

WORKFLOW = """name: Security

jobs:
  changes:
    outputs:
      scanned: ${{ github.event_name != 'pull_request' || steps.filter.outputs.scanned == 'true' }}
    steps:
      - id: languages
        env:
          EVERYTHING: ${{ github.event_name != 'pull_request' }}
      - id: filter
        with:
          filters: |
            backend:
              - 'backend/**'
            frontend:
              - 'frontend/**'
            workflows:
              - '.github/**'
            packages:
              - 'frontend/**'
            scanned:
              - 'backend/**'
              - 'frontend/**'

  codeql:
    needs: changes
    if: needs.changes.outputs.languages != '[]'

  gitleaks:
    runs-on: ubuntu-latest

  security:
    needs: [changes, codeql, gitleaks]
    if: always()
"""


def problems(workflow):
    with tempfile.TemporaryDirectory() as root:
        os.makedirs(os.path.join(root, ".github", "workflows"))
        with open(os.path.join(root, ".github", "workflows", "security.yml"), "w", encoding="utf-8") as file:
            file.write(workflow)
        return security_workflow.problems(root)


class Languages(unittest.TestCase):
    def test_a_pull_request_of_the_frontend_analyses_the_frontend_alone(self):
        self.assertEqual(
            security_workflow.languages({"EVERYTHING": "false", "FRONTEND": "true", "BACKEND": "false", "WORKFLOWS": "false"}),
            ["javascript-typescript"],
        )

    def test_a_pull_request_of_the_backend_analyses_rust_alone(self):
        self.assertEqual(security_workflow.languages({"EVERYTHING": "false", "BACKEND": "true"}), ["rust"])

    def test_a_pull_request_of_a_document_analyses_nothing(self):
        self.assertEqual(security_workflow.languages({"EVERYTHING": "false", "FRONTEND": "false"}), [])

    def test_a_push_and_the_weekly_run_analyse_every_language(self):
        self.assertEqual(security_workflow.languages({"EVERYTHING": "true"}), ["javascript-typescript", "rust", "actions"])


class Filter(unittest.TestCase):
    def test_a_filter_of_the_backend_that_also_reads_the_frontend_is_named(self):
        found = problems(WORKFLOW.replace("            backend:\n              - 'backend/**'\n", "            backend:\n              - 'backend/**'\n              - 'frontend/**'\n"))
        self.assertEqual(found, ["a pull request that changes only frontend/apps/partner/src/keycloak.ts runs the filter backend"])

    def test_a_filter_of_the_frontend_that_also_reads_the_backend_is_named(self):
        found = problems(WORKFLOW.replace("            packages:\n              - 'frontend/**'\n", "            packages:\n              - '**'\n"))
        self.assertEqual(
            found,
            [
                "a pull request that changes only backend/Cargo.toml runs the filter packages",
                "a pull request that changes only .github/workflows/ci.yml runs the filter packages",
                "a pull request that changes only docs/services.md runs the filter packages",
            ],
        )

    def test_a_filter_that_misses_its_part_is_named(self):
        found = problems(WORKFLOW.replace("            workflows:\n              - '.github/**'\n", "            workflows:\n              - '.github/*'\n"))
        self.assertEqual(found, ["a pull request that changes .github/workflows/ci.yml does not run the filter workflows"])

    def test_a_workflow_without_the_filter_names_each_part_it_misses(self):
        start = WORKFLOW.index("      - id: filter")
        found = problems(WORKFLOW[:start] + WORKFLOW[WORKFLOW.index("\n  codeql:"):])
        self.assertIn("a pull request that changes backend/Cargo.toml does not run the filter backend", found)
        self.assertIn("a pull request that changes frontend/apps/partner/src/keycloak.ts does not run the filter frontend", found)


class Gate(unittest.TestCase):
    def test_the_workflow_as_written_has_no_problem(self):
        self.assertEqual(problems(WORKFLOW), [])

    def test_a_job_the_gate_does_not_need_is_named(self):
        found = problems(WORKFLOW.replace("[changes, codeql, gitleaks]", "[changes, codeql]"))
        self.assertEqual(found, ["the job security does not need gitleaks, so it passes when gitleaks fails"])

    def test_a_gate_that_is_skipped_with_its_needs_is_named(self):
        found = problems(WORKFLOW.replace("    if: always()\n", ""))
        self.assertEqual(
            found, ["the job security does not run always, so a required check waits when a job it needs is skipped"]
        )

    def test_a_filter_that_also_holds_on_a_push_is_named(self):
        found = problems(WORKFLOW.replace("github.event_name != 'pull_request' || steps", "steps"))
        self.assertEqual(found, ["the output scanned is not true on a push and on the weekly run"])

    def test_the_job_that_tells_the_channel_stands_outside_the_gate_and_needs_what_the_gate_needs(self):
        notice = "\n  notice:\n    needs: [changes, codeql, gitleaks]\n    if: always() && github.event_name == 'schedule'\n"
        self.assertEqual(problems(WORKFLOW + notice), [])
        found = problems(WORKFLOW + notice.replace("[changes, codeql, gitleaks]", "[changes, codeql]"))
        self.assertEqual(found, ["the job notice does not need the jobs that security needs, so it does not name each job that failed"])

    def test_the_languages_that_are_not_all_analysed_on_a_push_are_named(self):
        found = problems(WORKFLOW.replace("EVERYTHING: ${{ github.event_name != 'pull_request' }}", "EVERYTHING: false"))
        self.assertEqual(found, ["the languages are not all analysed on a push and on the weekly run"])

    def test_a_workflow_without_the_gate_is_named(self):
        self.assertEqual(problems("jobs:\n  codeql:\n    runs-on: ubuntu-latest\n"), ["security.yml has no job security"])


if __name__ == "__main__":
    unittest.main()
