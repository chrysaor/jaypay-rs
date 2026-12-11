import unittest

from closed_issues import issues_of


class IssuesOfTest(unittest.TestCase):
    def test_closes_fixes_and_resolves_name_an_issue(self):
        self.assertEqual(issues_of("Closes #12\n\nFixes #7 and resolves #30", "o/r"), [7, 12, 30])

    def test_the_other_forms_of_the_words_count_too(self):
        self.assertEqual(issues_of("close #1, closed #2, fix #3, fixed #4, resolve #5, resolved #6", "o/r"), [1, 2, 3, 4, 5, 6])

    def test_part_of_names_no_issue(self):
        self.assertEqual(issues_of("Part of #492\n\nSee #40 and #41.", "o/r"), [])

    def test_a_colon_after_the_word_is_read(self):
        self.assertEqual(issues_of("Closes: #9", "o/r"), [9])

    def test_an_issue_is_named_once(self):
        self.assertEqual(issues_of("Closes #9\ncloses #9", "o/r"), [9])

    def test_a_link_to_an_issue_of_this_repository_is_read(self):
        self.assertEqual(issues_of("Closes https://github.com/o/r/issues/15", "o/r"), [15])
        self.assertEqual(issues_of("Closes o/r#16", "o/r"), [16])

    def test_an_issue_of_another_repository_is_left(self):
        self.assertEqual(issues_of("Closes https://github.com/other/place/issues/15", "o/r"), [])
        self.assertEqual(issues_of("Fixes other/place#16", "o/r"), [])

    def test_a_word_that_ends_like_one_of_them_names_none(self):
        self.assertEqual(issues_of("This discloses #5 and prefixes #6", "o/r"), [])

    def test_the_text_inside_a_code_span_or_a_code_block_is_not_read(self):
        self.assertEqual(issues_of("Write `Closes #3` in the text.\n\n```\nFixes #4\n```\n\nCloses #8", "o/r"), [8])

    def test_no_text_names_none(self):
        self.assertEqual(issues_of("", "o/r"), [])
        self.assertEqual(issues_of(None, "o/r"), [])


if __name__ == "__main__":
    unittest.main()
