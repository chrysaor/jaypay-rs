import os
import subprocess
import tempfile
import unittest

import affected_crates

ROOT = "/repo/backend"

METADATA = {
    "workspace_members": ["common 0.1.0", "id 0.1.0", "money 0.1.0", "payment 0.1.0", "banking 0.1.0"],
    "packages": [
        {"id": "common 0.1.0", "name": "common", "manifest_path": f"{ROOT}/libs/common/Cargo.toml", "dependencies": []},
        {"id": "id 0.1.0", "name": "id", "manifest_path": f"{ROOT}/libs/id/Cargo.toml", "dependencies": []},
        {
            "id": "money 0.1.0",
            "name": "money",
            "manifest_path": f"{ROOT}/services/money/Cargo.toml",
            "dependencies": [{"name": "common", "path": f"{ROOT}/libs/common"}, {"name": "serde"}],
        },
        {
            "id": "payment 0.1.0",
            "name": "payment",
            "manifest_path": f"{ROOT}/services/payment/Cargo.toml",
            "dependencies": [{"name": "common", "path": f"{ROOT}/libs/common"}, {"name": "id", "path": f"{ROOT}/libs/id"}],
        },
        {"id": "banking 0.1.0", "name": "banking", "manifest_path": f"{ROOT}/services/banking/Cargo.toml", "dependencies": []},
    ],
}


READS = {
    "banking": {"infra/docker/settlement-clickhouse", "docs/events/schemas/envelope.json"},
    "payment": {"backend/services/money/migrations"},
    "common": {"backend/services"},
}


def affected(*changed):
    return affected_crates.affected(METADATA, "/repo", list(changed), READS)


class AffectedCratesTest(unittest.TestCase):
    def test_a_change_outside_the_backend_tests_no_crate(self):
        self.assertEqual(affected("docs/errors.md", "frontend/apps/web/src/main.tsx"), [])

    def test_a_service_that_changed_is_tested_alone(self):
        self.assertEqual(affected("backend/services/money/src/lib.rs"), ["common", "money"])

    def test_a_file_of_one_crate_that_another_crate_reads_tests_both(self):
        self.assertEqual(affected("backend/services/money/migrations/0009_new.sql"), ["common", "money", "payment"])

    def test_a_crate_that_reads_a_changed_file_is_tested_without_the_crates_that_depend_on_it(self):
        self.assertEqual(affected("backend/services/banking/src/lib.rs"), ["banking", "common"])

    def test_a_library_that_changed_is_tested_with_the_crates_that_depend_on_it(self):
        self.assertEqual(affected("backend/libs/id/src/lib.rs"), ["id", "payment"])
        self.assertEqual(affected("backend/libs/common/src/lib.rs"), ["common", "money", "payment"])

    def test_a_file_of_the_workspace_itself_tests_every_crate(self):
        self.assertIsNone(affected("backend/Cargo.lock"))
        self.assertIsNone(affected("backend/services/money/src/lib.rs", "backend/rust-toolchain.toml"))

    def test_a_file_that_decides_how_the_backend_is_tested_tests_every_crate(self):
        for path in ("Makefile", ".github/workflows/ci.yml", "scripts/verify/verify.sh", "scripts/verify/affected_crates.py", "scripts/verify/backend_shares.py"):
            self.assertIsNone(affected(path), path)

    def test_a_file_the_rule_cannot_place_tests_every_crate(self):
        self.assertIsNone(affected("contracts/new.json"))
        self.assertIsNone(affected("rust-toolchain.toml"))
        self.assertIsNone(affected("docs/errors.md", "contracts/new.json"))

    def test_a_document_or_another_folder_without_a_reader_tests_no_crate(self):
        self.assertEqual(affected("README.md", "deploy/README.md", "infra/terraform/main.tf", "scripts/verify/check-docs.py", ".github/workflows/smoke.yml"), [])

    def test_a_crate_whose_folder_starts_like_another_is_not_mixed_up(self):
        self.assertEqual(affected("backend/services/moneyx/src/lib.rs"), None)

    def test_a_file_outside_the_backend_that_a_crate_reads_tests_that_crate(self):
        self.assertEqual(affected("infra/docker/settlement-clickhouse/init.sql"), ["banking"])
        self.assertEqual(affected("docs/events/schemas/envelope.json"), ["banking"])
        self.assertEqual(affected("docs/events/schemas/flow-step.v1.json"), [])
        self.assertEqual(affected("infra/docker/settlement-clickhouse-old/init.sql"), [])

    def test_the_paths_a_crate_reads_outside_the_backend_are_found_in_its_sources(self):
        source = 'include_str!("../../../../docs/events/schemas/envelope.json");\nlet x = root.join("infra/docker/compose.yaml");\nlet y = "../callers.json"; let z = "docs";\n'
        self.assertEqual(
            affected_crates.paths_read(source, {"docs", "infra"}),
            {"docs/events/schemas/envelope.json", "infra/docker/compose.yaml"},
        )

    def test_a_relative_path_counts_where_it_leads_to_a_file_that_exists(self):
        root = tempfile.mkdtemp()
        for folder in ("backend/services/payment/tests", "backend/services/money/migrations", "docs/events"):
            os.makedirs(os.path.join(root, folder))
        crate = os.path.join(root, "backend/services/payment")
        source = 'include_str!("../../../../docs/events");\nlet m = crate.join("../money/migrations");\nlet n = "../nowhere";\nlet root = "../../..";\n'
        self.assertEqual(
            affected_crates.relative_reads(source, os.path.join(crate, "tests"), crate, root),
            {"docs/events", "backend/services/money/migrations"},
        )


def git(root, *command):
    subprocess.run(
        ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", *command],
        cwd=root,
        check=True,
        capture_output=True,
    )


class ChangedFilesTest(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        git(self.root, "init", "-q", "-b", "main")
        os.makedirs(os.path.join(self.root, "one"))
        os.makedirs(os.path.join(self.root, "two"))
        with open(os.path.join(self.root, "one", "moved.rs"), "w", encoding="utf-8") as file:
            file.write("fn moved() {}\n" * 20)
        git(self.root, "add", "-A")
        git(self.root, "commit", "-q", "-m", "first")
        git(self.root, "checkout", "-q", "-b", "change")

    def test_a_file_that_moved_counts_where_it_was_and_where_it_is(self):
        git(self.root, "mv", "one/moved.rs", "two/moved.rs")
        git(self.root, "commit", "-q", "-m", "move")
        self.assertEqual(affected_crates.changed_files(self.root, "main"), ["one/moved.rs", "two/moved.rs"])

    def test_a_name_with_a_space_stays_one_path(self):
        with open(os.path.join(self.root, "two", "a name.sql"), "w", encoding="utf-8") as file:
            file.write("select 1;\n")
        self.assertEqual(affected_crates.changed_files(self.root, "main"), ["two/a name.sql"])


if __name__ == "__main__":
    unittest.main()
