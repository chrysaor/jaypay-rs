import json
import re
import subprocess
import sys

RULES = {
    "schema": [r"^backend/services/[^/]+/migrations/"],
    "contract": [r"^docs/api-contract\.md$", r"^docs/events/"],
    "workload": [r"^infra/docker/compose\.yaml$", r"^deploy/charts/", r"^deploy/envs/"],
    "gate": [r"^scripts/verify/", r"^\.github/workflows/"],
}


def labels_of(files):
    return {
        label for label, patterns in RULES.items()
        if any(re.search(pattern, file) for pattern in patterns for file in files)
    }


def changes(wanted, present):
    return sorted(wanted - present), sorted((present & set(RULES)) - wanted)


def gh(*arguments):
    return subprocess.run(["gh", *arguments], capture_output=True, text=True, check=True).stdout


def main(argv):
    repository, number = argv
    pull_request = f"repos/{repository}/pulls/{number}"
    issue = f"repos/{repository}/issues/{number}"
    names = gh("api", "--paginate", f"{pull_request}/files", "--jq", ".[] | .filename, .previous_filename // empty")
    present = set(json.loads(gh("api", issue, "--jq", "[.labels[].name]")))
    add, remove = changes(labels_of(names.splitlines()), present)
    if add:
        gh("api", "--method", "POST", f"{issue}/labels", *[f"--raw-field=labels[]={label}" for label in add])
    for label in remove:
        gh("api", "--method", "DELETE", f"{issue}/labels/{label}")
    print(f"pull-request-labels: added {add or 'none'}, removed {remove or 'none'}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
