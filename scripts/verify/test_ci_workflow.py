import os
import tempfile
import unittest

import ci_workflow

WORKFLOW = """jobs:
  changes:
    steps:
      - with:
          filters: |
            selftest_inside:
              - 'backend/Cargo.toml'
              - 'backend/services/one/**'
  backend-tests:
    strategy:
      matrix:
        include:
          - part: one
            packages: one
          - part: two
            packages: two three
          - part: rest
            exclude: one two three
  selftest-shares:
    strategy:
      matrix:
        share: [1, 2, 3]
    env:
      SELFTEST_SHARE: ${{ matrix.share }}/3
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
            ["ci.yml names no parts of the backend tests", "ci.yml has no filter selftest_inside", "ci.yml names no shares of the self-test"],
        )

    def test_a_share_of_the_selftest_that_no_job_runs_is_named(self):
        found = ci_workflow.problems(repository(WORKFLOW.replace("share: [1, 2, 3]", "share: [1, 2]")))
        self.assertEqual(found, ["ci.yml runs the shares 1, 2 of the self-test, not 1 to 3"])


if __name__ == "__main__":
    unittest.main()
