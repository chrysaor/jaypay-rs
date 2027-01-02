import glob
import os
import re
import sys


def backend_entries(workflow):
    entries = []
    for line in (job_block(workflow, "backend-tests") or "").splitlines():
        found = re.match(r"\s*(- )?(part|packages|exclude|share): (.+)$", line)
        if not found:
            continue
        if found.group(1) or not entries:
            entries.append({})
        entries[-1][found.group(2)] = found.group(3).strip()
    return entries


def backend_parts(workflow):
    packages, excluded = [], []
    for entry in backend_entries(workflow):
        if "share" in entry and not entry["share"].startswith("1/"):
            continue
        packages.extend(entry.get("packages", "").split())
        excluded.extend(entry.get("exclude", "").split())
    return packages, excluded


def share_problems(workflow):
    found, shares = [], {}
    for entry in backend_entries(workflow):
        if "share" not in entry:
            continue
        named = entry.get("packages", "").split()
        if len(named) != 1:
            found.append(f"the part {entry.get('part')} splits {' '.join(named)} into shares, and a share names one package")
            continue
        shares.setdefault(named[0], []).append(entry["share"])
    for package, listed in sorted(shares.items()):
        count = listed[0].split("/")[-1]
        ordered = sorted(listed, key=lambda share: [int(part) if part.isdigit() else -1 for part in share.split("/")])
        if ordered != [f"{share}/{count}" for share in range(1, len(listed) + 1)] or str(len(listed)) != count:
            found.append(f"{package} is tested in the shares {', '.join(ordered)}, not in 1/{count} to {count}/{count}")
    return sorted(set(found))


def workspace_packages(root):
    names = set()
    for manifest in glob.glob(os.path.join(root, "backend", "*", "*", "Cargo.toml")):
        with open(manifest, encoding="utf-8") as file:
            found = re.search(r'^name = "([^"]+)"', file.read(), re.M)
        if found:
            names.add(found.group(1))
    return names


def selftest_paths(selftest):
    paths = set(re.findall(r"\$(?:dir|clean)/((?:backend|frontend)/[A-Za-z0-9_./-]+)", selftest))
    return {path for path in paths if "planted" not in path}


def filtered_paths(workflow):
    listed = re.search(r"^ {12}selftest_inside:\n((?: {14}- .+\n)+)", workflow, re.M)
    if not listed:
        return None
    return {line.split("- ", 1)[1].strip().strip("'\"") for line in listed.group(1).splitlines()}


def selftest_shares(workflow):
    listed = re.search(r"^\s+share: \[([0-9, ]+)\]$", workflow, re.M)
    count = re.search(r"SELFTEST_SHARE: \$\{\{ matrix\.share \}\}/(\d+)$", workflow, re.M)
    if not listed or not count:
        return None
    return [int(share) for share in listed.group(1).split(",")], int(count.group(1))


WHOLE_GATE_JOBS = ("backend-tests", "frontend", "knowledge")
BACKEND_BASE = (
    "${{ github.event_name == 'pull_request' && !startsWith(github.base_ref, 'release/')"
    " && format('origin/{0}', github.base_ref) || '' }}"
)


def job_block(workflow, name):
    found = re.search(rf"^  {re.escape(name)}:\n((?:(?: {{4}}.*)?\n)*)", workflow, re.M)
    return found.group(1) if found else None


def gate_problems(workflow):
    found = []
    for name in WHOLE_GATE_JOBS:
        block = job_block(workflow, name)
        if block is None:
            found.append(f"ci.yml has no job {name}")
        elif re.search(r"^    if:", block, re.M):
            found.append(f"the job {name} runs only for some changes, and every pull request reports it")
    knowledge = job_block(workflow, "knowledge")
    if knowledge and (not re.search(r"^      - run: make knowledge$", knowledge, re.M)
                      or re.search(r"^ +(?:- )?(?:if|needs|continue-on-error) *:", knowledge, re.M)):
        found.append("the knowledge job must run make knowledge independently and report failures")
    backend = job_block(workflow, "backend") or ""
    if knowledge and not {
        "    needs: [changes, backend-tests, knowledge]",
        "    if: always()",
        "          KNOWLEDGE: ${{ needs.knowledge.result }}",
        '          test "$KNOWLEDGE" = success',
    }.issubset(backend.splitlines()):
        found.append("the backend summary must require knowledge success for the release gate")
    if f"      BACKEND_BASE: {BACKEND_BASE}\n" not in (job_block(workflow, "changes") or ""):
        found.append("the job changes must name a BACKEND_BASE only for a pull request that is not for a release branch, so main tests every crate")
    if "      VERIFY_BACKEND_AFFECTED: ${{ needs.changes.outputs.backend }}\n" not in (job_block(workflow, "backend-tests") or ""):
        found.append("the job backend-tests does not take the affected crates from the job changes")
    return found


def problems(root):
    with open(os.path.join(root, ".github", "workflows", "ci.yml"), encoding="utf-8") as file:
        workflow = file.read()
    with open(os.path.join(root, "scripts", "verify", "verify-selftest.sh"), encoding="utf-8") as file:
        selftest = file.read()
    found = []
    packages, excluded = backend_parts(workflow)
    known = workspace_packages(root)
    if not packages or not excluded:
        found.append("ci.yml names no parts of the backend tests")
    for package in sorted(set(packages) - set(excluded)):
        found.append(f"{package} is tested in a part of its own and again in the part that excludes the others")
    for package in sorted(set(excluded) - set(packages)):
        found.append(f"{package} is excluded from the last part and tested in no part")
    for package in sorted(set(packages)):
        if packages.count(package) > 1:
            found.append(f"{package} is tested in two parts")
    for package in sorted(set(packages) - known):
        found.append(f"{package} is no package of the workspace")
    filtered = filtered_paths(workflow)
    if filtered is None:
        found.append("ci.yml has no filter selftest_inside")
    else:
        for path in sorted(selftest_paths(selftest)):
            if path not in filtered and f"{path}/**" not in filtered:
                found.append(f"verify-selftest.sh reads {path}, which the filter selftest_inside does not name")
    shares = selftest_shares(workflow)
    if shares is None:
        found.append("ci.yml names no shares of the self-test")
    elif sorted(shares[0]) != list(range(1, shares[1] + 1)):
        found.append(f"ci.yml runs the shares {', '.join(str(share) for share in shares[0])} of the self-test, not 1 to {shares[1]}")
    return found + share_problems(workflow) + gate_problems(workflow)


def main():
    found = problems(sys.argv[1] if len(sys.argv) > 1 else ".")
    for problem in found:
        print(f"ci-workflow: {problem}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
