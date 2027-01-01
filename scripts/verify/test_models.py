import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

import models

PASSED = "12 states generated, 7 distinct states found, 0 states left on queue.\nModel checking completed. No error has been found.\n"
VIOLATED = "Error: Invariant Covers is violated.\n9 states generated, 5 distinct states found, 2 states left on queue.\n"


def case(expected, **more):
    return {"case": "c", "module": "M", "constants": {"Rule": "Id", "N": 4}, "invariants": ["Covers"], "expected": expected, **more}


class Verdict(unittest.TestCase):
    def test_a_case_that_passes_over_its_recorded_states_is_accepted(self):
        self.assertIsNone(models.verdict(case("PASS", distinct=7), PASSED))

    def test_a_case_that_passes_over_other_states_is_refused(self):
        self.assertIn("7 distinct states", models.verdict(case("PASS", distinct=8), PASSED))

    def test_a_case_that_was_to_pass_and_violates_is_refused(self):
        self.assertIn("Invariant Covers is violated", models.verdict(case("PASS", distinct=5), VIOLATED))

    def test_a_counterexample_that_is_found_is_accepted(self):
        self.assertIsNone(models.verdict(case("FAIL"), VIOLATED))
        self.assertIsNone(models.verdict(case("WITNESS"), VIOLATED))

    def test_a_counterexample_that_stops_failing_is_refused(self):
        self.assertIn("passed", models.verdict(case("FAIL"), PASSED))

    def test_a_violation_of_an_invariant_the_case_does_not_name_is_refused(self):
        self.assertIn("does not name", models.verdict({**case("FAIL"), "invariants": ["Safe"]}, VIOLATED))

    def test_a_check_that_did_not_complete_is_refused(self):
        self.assertIn("did not complete", models.verdict(case("FAIL"), "Parsing file M.tla\nError: unknown operator\n"))
        self.assertIn("did not complete", models.verdict(case("PASS", distinct=7), ""))


class Suites(unittest.TestCase):
    def suite(self, cases, modules=("M",)):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        folder = root / "models" / "gate"
        folder.mkdir(parents=True)
        for module in modules:
            (folder / f"{module}.tla").write_text(f"---- MODULE {module} ----\n====\n")
        (folder / "cases.json").write_text(json.dumps(cases))
        return root / "models", root / "work"

    def test_a_configuration_names_the_constants_the_invariants_and_the_properties(self):
        text = models.configuration(case("PASS", distinct=7, properties=["EventuallyClear"]))
        self.assertEqual(
            text,
            'SPECIFICATION Spec\nCONSTANTS\n  Rule = "Id"\n  N = 4\nINVARIANTS Covers\nPROPERTY EventuallyClear\n',
        )

    def test_prepare_writes_a_folder_for_each_case(self):
        root, work = self.suite([case("FAIL")])
        self.assertEqual(models.prepare(root, work), [])
        folder = work / "gate" / "c"
        self.assertEqual((folder / "module").read_text(), "M\n")
        self.assertTrue((folder / "M.tla").is_file())
        self.assertTrue((folder / "M.cfg").is_file())

    def test_a_case_that_was_not_run_is_refused(self):
        root, work = self.suite([case("FAIL")])
        models.prepare(root, work)
        self.assertEqual(models.judge(root, work), ["gate/c: was not run"])

    def test_a_run_of_every_case_is_accepted(self):
        root, work = self.suite([case("FAIL")])
        models.prepare(root, work)
        (work / "gate" / "c" / "log.txt").write_text(VIOLATED)
        self.assertEqual(models.judge(root, work), [])

    def run_models(self, jobs=None, script=""):
        root, work = self.suite([case("FAIL", case=name) for name in ("a", "b", "c")])
        self.assertEqual(models.prepare(root, work), [])
        java = work / "java"
        java.write_text('#!/bin/sh\necho "$*"\n' + script + "\n" + f"echo '{VIOLATED}'\nexit 12\n")
        java.chmod(0o755)
        env = {"PATH": f"{work}:{os.environ['PATH']}", "TMPDIR": str(work.parent)}
        if jobs is not None:
            env["MODEL_JOBS"] = jobs
        result = subprocess.run(["sh", Path(__file__).with_name("run-models.sh")],
                                cwd=work, env=env, capture_output=True, text=True, timeout=15)
        return result, root, work

    def test_two_cases_start_together_and_use_separate_files_with_one_worker_each(self):
        result, root, work = self.run_models(script="""
if [ "$(basename "$PWD")" = a ]; then
  for i in 1 2 3 4 5 6 7 8 9 10; do
    [ -f ../b/log.txt ] && break
    sleep 0.1
  done
  [ -f ../b/log.txt ] || exit 1
fi
""")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(models.judge(root, work), [])
        for name in ("a", "b", "c"):
            log = (work / "gate" / name / "log.txt").read_text()
            self.assertIn("-workers 1 ", log)
            self.assertIn(f"-Djava.io.tmpdir={work.parent}/tlc/gate/{name} ", log)
            self.assertIn(f"-metadir {work.parent}/tlc/gate/{name}/states", log)

    def test_one_job_keeps_running_after_a_crash_and_the_judge_rejects_only_the_incomplete_case(self):
        result, root, work = self.run_models("1", '[ "$(basename "$PWD")" = a ] && exit 255')
        self.assertEqual(result.returncode, 0, result.stderr)
        problems = models.judge(root, work)
        self.assertEqual(len(problems), 1)
        self.assertIn("gate/a: was to violate an invariant and the check did not complete", problems[0])

    def test_refuse_unbounded_or_excessive_jobs_before_starting_tlc(self):
        for jobs in ("0", "3"):
            result, _, work = self.run_models(jobs)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(list(work.glob("*/*/log.txt")), [])

    def test_a_folder_without_a_suite_is_refused(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.assertEqual(models.judge(root, root / "work"), [f"{root}: no case of a model is listed"])

    def test_a_module_no_case_checks_is_refused(self):
        root, work = self.suite([case("FAIL")], modules=("M", "Other"))
        self.assertIn("gate: no case checks Other.tla", models.prepare(root, work))

    def test_a_case_of_a_missing_module_is_refused(self):
        root, work = self.suite([{**case("FAIL"), "module": "Gone"}])
        self.assertIn("gate/c: no module Gone.tla", models.prepare(root, work))

    def test_a_case_listed_twice_is_refused(self):
        root, work = self.suite([case("FAIL"), case("FAIL")])
        self.assertIn("gate: the case c is listed twice", models.cases_of(root / "gate")[1])

    def test_a_case_that_passes_without_its_states_is_refused(self):
        root, work = self.suite([case("PASS")])
        self.assertTrue(any("pins its count" in problem for problem in models.prepare(root, work)))

    def test_an_unknown_expectation_is_refused(self):
        root, work = self.suite([case("MAYBE")])
        self.assertTrue(any("expected is MAYBE" in problem for problem in models.prepare(root, work)))


if __name__ == "__main__":
    unittest.main()
