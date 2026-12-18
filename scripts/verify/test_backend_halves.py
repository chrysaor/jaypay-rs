import json
import os
import tempfile
import unittest

import backend_halves


def repository(halves, tests=("slow", "slower", "quick", "new")):
    root = tempfile.mkdtemp()
    os.makedirs(os.path.join(root, "scripts", "verify"))
    with open(os.path.join(root, "scripts", "verify", "backend-halves.json"), "w", encoding="utf-8") as file:
        json.dump(halves, file)
    folder = os.path.join(root, "backend", "services", "one", "tests")
    os.makedirs(os.path.join(folder, "support"))
    for test in tests:
        open(os.path.join(folder, f"{test}.rs"), "w", encoding="utf-8").close()
    open(os.path.join(folder, "support", "mod.rs"), "w", encoding="utf-8").close()
    return root


class BackendHalvesTest(unittest.TestCase):
    def test_the_second_half_runs_the_binaries_the_list_names(self):
        root = repository({"one": ["slower", "slow"]})
        self.assertEqual(backend_halves.targets(root, "second", ["one"]), ["--test", "slow", "--test", "slower"])

    def test_the_first_half_runs_the_unit_tests_and_every_binary_the_list_does_not_name_a_new_one_too(self):
        root = repository({"one": ["slower", "slow"]})
        self.assertEqual(
            backend_halves.targets(root, "first", ["one"]),
            ["--lib", "--bins", "--test", "new", "--test", "quick"],
        )

    def test_a_name_on_the_list_that_is_no_test_binary_of_the_crate_fails(self):
        root = repository({"one": ["slow", "renamed"]})
        with self.assertRaisesRegex(backend_halves.Refused, "renamed is on the list of one, and one has no tests/renamed.rs"):
            backend_halves.targets(root, "second", ["one"])

    def test_a_list_that_leaves_the_first_half_empty_fails(self):
        root = repository({"one": ["slow", "slower", "quick", "new"]})
        with self.assertRaisesRegex(backend_halves.Refused, "the list of one names every test binary"):
            backend_halves.targets(root, "first", ["one"])

    def test_a_half_of_a_crate_without_a_list_fails(self):
        root = repository({"one": ["slow"]})
        with self.assertRaisesRegex(backend_halves.Refused, "two has no list in scripts/verify/backend-halves.json"):
            backend_halves.targets(root, "second", ["two"])

    def test_a_half_of_more_than_one_crate_fails(self):
        root = repository({"one": ["slow"]})
        with self.assertRaisesRegex(backend_halves.Refused, "a half names one crate, not one two"):
            backend_halves.targets(root, "first", ["one", "two"])

    def test_a_half_that_is_neither_first_nor_second_fails(self):
        root = repository({"one": ["slow"]})
        with self.assertRaisesRegex(backend_halves.Refused, "third is no half, send first or second"):
            backend_halves.targets(root, "third", ["one"])

    def test_the_list_of_the_repository_names_test_binaries_of_its_crates(self):
        root = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
        with open(os.path.join(root, "scripts", "verify", "backend-halves.json"), encoding="utf-8") as file:
            halves = json.load(file)
        for crate in halves:
            self.assertTrue(backend_halves.targets(root, "first", [crate]))
            self.assertTrue(backend_halves.targets(root, "second", [crate]))


if __name__ == "__main__":
    unittest.main()
