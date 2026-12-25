import importlib
import tempfile
import unittest
from pathlib import Path

docs = importlib.import_module("check-docs")


class DecisionIndexTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.folder = self.root / "docs/decisions"
        self.archive = self.folder / "archive/0.21.0"
        self.archive.mkdir(parents=True)
        self.catalog = "| [0.21.0](archive/0.21.0/README.md) | 2026-12-21 | 1 |\n"
        (self.folder / "README.md").write_text(self.catalog)
        self.row = "| [0187](0187-checkpoint.md) | Checkpoint | 0.21.0 | accepted | evidence |\n"
        self.index = self.archive / "README.md"
        self.index.write_text(self.row)
        (self.archive / "0187-checkpoint.md").write_text("# 0187. Checkpoint\n\n## Release\n\n0.21.0\n")

    def test_legacy_links_use_an_independent_numbering(self):
        legacy = self.folder / "archive/legacy"
        legacy.mkdir()
        (legacy / "README.md").write_text("| [0187](https://example.org/java) | Legacy | 0.9.0 |\n")
        self.assertEqual(docs.check_decisions(self.root), [])

    def test_an_archive_needs_its_own_index(self):
        self.index.unlink()
        self.assertIn("docs/decisions/archive/0.21.0/README.md is missing", docs.check_decisions(self.root))

    def test_an_index_cannot_keep_a_record_that_moved_out(self):
        (self.archive / "0187-checkpoint.md").unlink()
        self.assertTrue(docs.check_decisions(self.root))

    def test_only_the_recent_folder_counts_towards_the_limit(self):
        for number in range(100):
            (self.folder / f"{number:04}-test.md").write_text("## Release\n\n0.22.0\n")
        (self.folder / "README.md").write_text(self.catalog + "".join(
            f"| [{number:04}]({number:04}-test.md) | Test | 0.22.0 | accepted | evidence |\n"
            for number in range(100)))
        self.assertEqual(docs.check_decisions(self.root), [])
        (self.folder / "0100-test.md").touch()
        self.assertIn("docs/decisions holds 101 records and may hold 100", docs.check_decisions(self.root)[0])

    def test_unreleased_records_can_carry_the_release_marker(self):
        (self.folder / "0188-test.md").write_text("## Release\n\n0.22.0 (unreleased)\n")
        row = "| [0188](0188-test.md) | Test | 0.22.0 (unreleased) | open | evidence |\n"
        (self.folder / "README.md").write_text(self.catalog + row)
        self.assertEqual(docs.check_decisions(self.root), [])

    def test_the_catalog_links_each_release_once_and_counts_its_records(self):
        for row in ["", self.catalog * 2, self.catalog.replace("1 |", "2 |"),
                    self.catalog.replace("archive/0.21.0", "archive/0.20.0")]:
            with self.subTest(row=row):
                (self.folder / "README.md").write_text(row)
                self.assertTrue(docs.check_decisions(self.root))

    def test_a_number_range_is_not_a_release(self):
        self.archive.rename(self.folder / "archive/0151-0200")
        self.assertTrue(docs.check_decisions(self.root))

    def test_the_index_names_every_own_record_once_with_its_release(self):
        for row in ["", self.row * 2, self.row.split("0.21.0")[0], self.row.replace("0.21.0", "0.22.0"),
                    self.row.replace("0187-checkpoint", "0187-missing"), self.row.replace("[0187]", "[0186]")]:
            with self.subTest(row=row):
                self.index.write_text(row)
                self.assertTrue(docs.check_decisions(self.root))

    def test_an_archive_has_the_release_of_the_records_in_it(self):
        self.archive.rename(self.folder / "archive/0.20.0")
        self.assertTrue(docs.check_decisions(self.root))

    def test_a_number_cannot_be_reused_after_its_release(self):
        (self.folder / "README.md").write_text(self.row.replace("checkpoint", "other"))
        (self.folder / "0187-other.md").write_text("## Release\n\n0.21.0\n")
        self.assertTrue(docs.check_decisions(self.root))


if __name__ == "__main__":
    unittest.main()
