import unittest

import npm_packages

ALLOWED = {"licences": ["MIT", "ISC"], "installScripts": {"fsevents": "An optional package of macOS."}}
REGISTRY = "https://registry.npmjs.org/"


def package(licence="MIT", **fields):
    return {"version": "1.0.0", "resolved": REGISTRY + "x/-/x-1.0.0.tgz", "license": licence, **fields}


def lock(**packages):
    entries = {"": {"name": "root"}, "apps/web": {"name": "@site/web"}, "node_modules/@site/web": {"link": True}}
    entries["node_modules/fsevents"] = package(hasInstallScript=True)
    entries.update({f"node_modules/{name}": fields for name, fields in packages.items()})
    return {"packages": entries}


class Packages(unittest.TestCase):
    def test_a_lock_file_with_allowed_licences_and_a_listed_script_has_no_problem(self):
        self.assertEqual(npm_packages.problems(lock(react=package(), glob=package("ISC")), ALLOWED), [])

    def test_a_new_package_with_an_install_script_is_named(self):
        found = npm_packages.problems(lock(evil=package(hasInstallScript=True)), ALLOWED)
        self.assertEqual(found, ["evil 1.0.0 has an install script and is not listed with a reason"])

    def test_a_script_listed_without_a_reason_is_named(self):
        allowed = {"licences": ["MIT"], "installScripts": {"fsevents": " "}}
        found = npm_packages.problems(lock(), allowed)
        self.assertEqual(found, ["fsevents 1.0.0 has an install script and is not listed with a reason"])

    def test_a_listed_script_of_a_package_that_is_gone_is_named(self):
        allowed = {"licences": ["MIT"], "installScripts": {**ALLOWED["installScripts"], "gone": "It was needed once."}}
        found = npm_packages.problems(lock(), allowed)
        self.assertEqual(found, ["gone is listed with an install script and the lock file has no such package"])

    def test_a_licence_that_is_not_allowed_and_a_missing_one_are_named(self):
        found = npm_packages.problems(lock(copyleft=package("GPL-3.0-only"), bare=package(None)), ALLOWED)
        self.assertEqual(
            found,
            ["bare 1.0.0 names no licence", "copyleft 1.0.0 has the licence GPL-3.0-only, which is not allowed"],
        )

    def test_a_nested_package_is_checked_under_its_own_name(self):
        entries = lock()
        entries["packages"]["node_modules/a/node_modules/evil"] = package(hasInstallScript=True)
        found = npm_packages.problems(entries, ALLOWED)
        self.assertEqual(found, ["evil 1.0.0 has an install script and is not listed with a reason"])

    def test_a_package_from_another_place_than_the_registry_is_named(self):
        found = npm_packages.problems(lock(fork=package(resolved="git+ssh://git@github.com/someone/fork.git#abc")), ALLOWED)
        self.assertEqual(found, ["fork 1.0.0 does not come from the npm registry"])


class Npmrc(unittest.TestCase):
    def test_the_settings_as_written_have_no_problem(self):
        self.assertEqual(npm_packages.npmrc_problems("ignore-scripts=true\nmin-release-age=5\n"), [])

    def test_a_missing_file_fails_both_settings(self):
        self.assertEqual(
            npm_packages.npmrc_problems(""),
            [".npmrc does not turn install scripts off", ".npmrc sets no wait for a new release"],
        )

    def test_scripts_turned_on_again_are_named(self):
        found = npm_packages.npmrc_problems("ignore-scripts=false\nmin-release-age=5\n")
        self.assertEqual(found, [".npmrc does not turn install scripts off"])


if __name__ == "__main__":
    unittest.main()
