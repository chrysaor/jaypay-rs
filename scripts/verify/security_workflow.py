import json
import os
import re
import sys

LANGUAGE_OF = (("FRONTEND", "javascript-typescript"), ("BACKEND", "rust"), ("WORKFLOWS", "actions"))
GATE = "security"
NOTICE = "notice"
PULL_REQUESTS = (
    ("frontend/apps/partner/src/keycloak.ts", {"frontend", "packages", "scanned"}),
    ("backend/Cargo.toml", {"backend", "scanned"}),
    (".github/workflows/ci.yml", {"workflows"}),
    ("docs/services.md", set()),
)


def languages(environment):
    everything = environment.get("EVERYTHING") == "true"
    return [language for area, language in LANGUAGE_OF if everything or environment.get(area) == "true"]


def jobs(workflow):
    body = workflow.split("\njobs:\n", 1)[1] if "\njobs:\n" in workflow else ""
    blocks, name = {}, None
    for line in body.splitlines():
        found = re.match(r"  ([A-Za-z0-9_-]+):\s*$", line)
        if found:
            name = found.group(1)
            blocks[name] = []
        elif name:
            blocks[name].append(line)
    return {name: "\n".join(lines) for name, lines in blocks.items()}


def filters(changes):
    found, name, indent = {}, None, None
    for line in changes.splitlines():
        if indent is None:
            if re.match(r"^\s+filters: \|$", line):
                indent = len(line) - len(line.lstrip()) + 2
            continue
        if line.strip() and len(line) - len(line.lstrip()) < indent:
            break
        named = re.match(r"^ {%d}([A-Za-z0-9_-]+):$" % indent, line)
        listed = re.match(r"^\s+- '([^']+)'$", line)
        if named:
            name = named.group(1)
            found[name] = []
        elif listed and name:
            found[name].append(listed.group(1))
    return found


def matches(glob, path):
    pattern = re.escape(glob).replace(r"\*\*/", "(?:.*/)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*")
    return re.fullmatch(pattern, path) is not None


def filter_problems(changes):
    found, written = [], filters(changes)
    for path, wanted in PULL_REQUESTS:
        for name in sorted(set(written) | wanted):
            ran = any(matches(glob, path) for glob in written.get(name, []))
            if ran and name not in wanted:
                found.append(f"a pull request that changes only {path} runs the filter {name}")
            elif name in wanted and not ran:
                found.append(f"a pull request that changes {path} does not run the filter {name}")
    return found


def problems(root):
    with open(os.path.join(root, ".github", "workflows", "security.yml"), encoding="utf-8") as file:
        found_jobs = jobs(file.read())
    found = []
    gate = found_jobs.get(GATE)
    if gate is None:
        return [f"security.yml has no job {GATE}"]
    if not re.search(r"^    if: always\(\)$", gate, re.M):
        found.append(f"the job {GATE} does not run always, so a required check waits when a job it needs is skipped")
    needed = re.search(r"^    needs: \[(.*)\]$", gate, re.M)
    needs = {name.strip() for name in needed.group(1).split(",")} if needed else set()
    for name in sorted(set(found_jobs) - {GATE, NOTICE} - needs):
        found.append(f"the job {GATE} does not need {name}, so it passes when {name} fails")
    told = re.search(r"^    needs: \[(.*)\]$", found_jobs.get(NOTICE, ""), re.M)
    if NOTICE in found_jobs and {name.strip() for name in (told.group(1).split(",") if told else [])} != needs:
        found.append(f"the job {NOTICE} does not need the jobs that {GATE} needs, so it does not name each job that failed")
    for name, block in sorted(found_jobs.items()):
        if name not in (GATE, NOTICE) and re.search(r"^    if: always\(\)", block, re.M) is None and "needs.changes.outputs" in block:
            if not re.search(r"^    needs: (changes|\[.*\bchanges\b.*\])$", block, re.M):
                found.append(f"the job {name} reads the outputs of changes and does not need it")
    changes = found_jobs.get("changes", "")
    for name, value in re.findall(r"^      ([a-z]+): (\$\{\{.*steps\.filter\.outputs\..*\}\})$", changes, re.M):
        if "github.event_name != 'pull_request' || steps.filter.outputs." not in value:
            found.append(f"the output {name} is not true on a push and on the weekly run")
    if "EVERYTHING: ${{ github.event_name != 'pull_request' }}" not in changes:
        found.append("the languages are not all analysed on a push and on the weekly run")
    return found + filter_problems(changes)


def main():
    if sys.argv[1:2] == ["languages"]:
        print(f"languages={json.dumps(languages(os.environ))}")
        return 0
    found = problems(sys.argv[1] if len(sys.argv) > 1 else ".")
    for problem in found:
        print(f"security-workflow: {problem}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
