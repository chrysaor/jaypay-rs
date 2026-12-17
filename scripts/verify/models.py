#!/usr/bin/env python3
import json
import re
import shutil
import sys
from pathlib import Path

EXPECTED = ("PASS", "FAIL", "WITNESS")
COMPLETED = "Model checking completed. No error has been found."
VIOLATED = re.compile(r"Invariant (\w+) is violated")
DISTINCT = re.compile(r"([0-9,]+) states generated, ([0-9,]+) distinct states found")


def suites(models):
    return sorted(path.parent for path in Path(models).glob("*/cases.json"))


def cases_of(suite):
    cases = json.loads((suite / "cases.json").read_text())
    problems = []
    names = [case["case"] for case in cases]
    for name in sorted({name for name in names if names.count(name) > 1}):
        problems.append(f"{suite.name}: the case {name} is listed twice")
    modules = {path.stem for path in suite.glob("*.tla")}
    for case in cases:
        if case["expected"] not in EXPECTED:
            problems.append(f"{suite.name}/{case['case']}: expected is {case['expected']}, not one of {', '.join(EXPECTED)}")
        if case["module"] not in modules:
            problems.append(f"{suite.name}/{case['case']}: no module {case['module']}.tla")
        if not case["invariants"]:
            problems.append(f"{suite.name}/{case['case']}: names no invariant")
        if (case["expected"] == "PASS") != ("distinct" in case):
            problems.append(f"{suite.name}/{case['case']}: only a case that passes pins its count of distinct states")
    for module in sorted(modules - {case["module"] for case in cases}):
        problems.append(f"{suite.name}: no case checks {module}.tla")
    return cases, problems


def constant(value):
    return json.dumps(value) if isinstance(value, str) else str(value)


def configuration(case):
    lines = ["SPECIFICATION Spec", "CONSTANTS"]
    lines += [f"  {name} = {constant(value)}" for name, value in case["constants"].items()]
    lines.append("INVARIANTS " + " ".join(case["invariants"]))
    lines += [f"PROPERTY {name}" for name in case.get("properties", [])]
    return "\n".join(lines) + "\n"


def verdict(case, log):
    counted = DISTINCT.findall(log)
    violated = VIOLATED.search(log)
    if case["expected"] == "PASS":
        if COMPLETED not in log:
            return f"was to pass and did not: {violated[0] if violated else 'the check did not complete'}"
        distinct = int(counted[-1][1].replace(",", "")) if counted else None
        if distinct != case["distinct"]:
            return f"passed over {distinct} distinct states, and its record says {case['distinct']}"
        return None
    if COMPLETED in log:
        return f"was to violate one of {', '.join(case['invariants'])} and passed"
    if not violated:
        return "was to violate an invariant and the check did not complete"
    if violated[1] not in case["invariants"]:
        return f"violated {violated[1]}, which it does not name"
    return None


def prepare(models, work):
    problems = []
    for suite in suites(models):
        cases, found = cases_of(suite)
        problems += found
        for case in cases:
            folder = Path(work) / suite.name / case["case"]
            folder.mkdir(parents=True)
            for module in suite.glob("*.tla"):
                shutil.copy(module, folder)
            (folder / f"{case['module']}.cfg").write_text(configuration(case))
            (folder / "module").write_text(case["module"] + "\n")
    return problems


def judge(models, work):
    problems = []
    checked = 0
    for suite in suites(models):
        cases, found = cases_of(suite)
        problems += found
        for case in cases:
            log = Path(work) / suite.name / case["case"] / "log.txt"
            checked += 1
            if not log.is_file():
                problems.append(f"{suite.name}/{case['case']}: was not run")
                continue
            problem = verdict(case, log.read_text())
            if problem:
                problems.append(f"{suite.name}/{case['case']}: {problem} (see {log})")
    if not checked:
        problems.append(f"{models}: no case of a model is listed")
    return problems


def main(argv):
    if len(argv) != 4 or argv[1] not in ("prepare", "judge"):
        print("usage: models.py prepare|judge <models> <work>", file=sys.stderr)
        return 2
    problems = (prepare if argv[1] == "prepare" else judge)(argv[2], argv[3])
    for problem in problems:
        print(f"models: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
