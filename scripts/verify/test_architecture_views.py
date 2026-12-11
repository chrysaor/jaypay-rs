import os
import tempfile
import unittest

import architecture_views as views

ASSESSMENT = "| Capability | State | Evidence |\n| --- | --- | --- |\n| A | Verified | [testing](../testing.md) |\n| B | Planned | [#1](https://example.org/1) |\n"


class ArchitectureViewsTest(unittest.TestCase):
    def repository(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.write(folder.name, "docs/testing.md", "# Testing\n")
        for language in views.LANGUAGES:
            up = "../" if language else ""
            headings = [f"{heading} {language}".strip() for heading in views.SECTIONS]
            named = "".join(f"{number}. **{heading}**: text.\n" for number, heading in enumerate(headings, 1))
            self.write(folder.name, self.path(language, views.INDEX), f"# Architecture\n\n## Views\n\n[System](system.md)\n\n{named}")
            for name in views.VIEWS:
                text = "# View\n\n" + "".join(
                    f"## {heading}\n\n{ASSESSMENT.replace('../', '../' + up) if number == 1 else 'Text.'}\n\n" for number, heading in enumerate(headings)
                )
                self.write(folder.name, self.path(language, name), text)
        return folder.name

    def path(self, language, name):
        return os.path.join(views.FOLDER, language, name)

    def write(self, root, path, text):
        os.makedirs(os.path.dirname(os.path.join(root, path)), exist_ok=True)
        with open(os.path.join(root, path), "w", encoding="utf-8") as handle:
            handle.write(text)

    def change(self, root, path, old, new):
        with open(os.path.join(root, path), encoding="utf-8") as handle:
            text = handle.read()
        self.assertIn(old, text)
        self.write(root, path, text.replace(old, new))

    def test_eight_views_in_three_languages_pass(self):
        self.assertEqual(views.problems_of(self.repository()), [])

    def test_a_missing_view_is_named(self):
        root = self.repository()
        os.remove(os.path.join(root, self.path("", "risks.md")))
        self.assertIn("docs/architecture/risks.md is missing", views.problems_of(root))

    def test_a_missing_translation_is_named(self):
        root = self.repository()
        os.remove(os.path.join(root, self.path("ja", "devops.md")))
        self.assertIn("docs/architecture/ja/devops.md is missing", views.problems_of(root))

    def test_a_ninth_view_is_refused(self):
        root = self.repository()
        self.write(root, self.path("", "performance.md"), "# Performance\n")
        self.assertIn("docs/architecture/performance.md is not one of the eight views or their index", views.problems_of(root))

    def test_a_view_without_its_target_section_is_named(self):
        root = self.repository()
        self.change(root, self.path("", "system.md"), "## Target Architecture\n\nText.\n\n", "")
        self.assertTrue(any(problem.startswith("docs/architecture/system.md has the sections") for problem in views.problems_of(root)))

    def test_a_translation_with_a_section_its_index_does_not_name_is_named(self):
        root = self.repository()
        self.change(root, self.path("ko", "system.md"), "## Assessment ko", "## Review")
        self.assertTrue(any(problem.startswith("docs/architecture/ko/system.md has the sections") for problem in views.problems_of(root)))

    def test_an_index_that_names_four_sections_is_named(self):
        root = self.repository()
        self.change(root, self.path("ja", views.INDEX), "5. **Next Steps ja**: text.\n", "")
        self.assertIn("docs/architecture/ja/README.md does not name the 5 sections of a view as a numbered list", views.problems_of(root))

    def test_a_state_outside_the_five_leaves_the_assessment_without_one(self):
        root = self.repository()
        self.change(root, self.path("", "quality.md"), "| Verified |", "| Done |")
        self.change(root, self.path("", "quality.md"), "| Planned |", "| Soon |")
        self.assertTrue(any("docs/architecture/quality.md names no state" in problem for problem in views.problems_of(root)))

    def test_a_link_to_a_file_that_is_gone_is_named(self):
        root = self.repository()
        os.remove(os.path.join(root, "docs/testing.md"))
        self.assertIn("docs/architecture/system.md links to docs/testing.md, which does not exist", views.problems_of(root))

    def test_a_translation_that_kept_an_old_state_is_named(self):
        root = self.repository()
        self.change(root, self.path("", "security.md"), "| Planned |", "| Implemented |")
        self.assertIn("docs/architecture/ko/security.md differs from docs/architecture/security.md in the states of its assessment", views.problems_of(root))

    def test_a_translation_that_misses_a_link_is_named(self):
        root = self.repository()
        self.change(root, self.path("ja", "operations.md"), "[#1](https://example.org/1)", "#1")
        self.assertIn("docs/architecture/ja/operations.md differs from docs/architecture/operations.md in the links", views.problems_of(root))


if __name__ == "__main__":
    unittest.main()
