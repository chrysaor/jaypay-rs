import json
import subprocess
import sys
import time

PASSED = {"pass", "skipping"}
RUNNING = {"pending"}


def decide(checks, own):
    others = [check for check in checks if check["name"] != own]
    buckets = {check["bucket"] for check in others}
    if buckets - PASSED - RUNNING:
        return "stop"
    if not others or buckets & RUNNING:
        return "wait"
    return "merge"


def merge_when_checks_pass(read, merge, sleep, own, attempts, interval=30):
    for attempt in range(attempts):
        checks = read()
        decision = decide(checks, own)
        if decision == "merge":
            merge()
            return 0
        if decision == "stop":
            for check in checks:
                if check["name"] != own and check["bucket"] not in PASSED | RUNNING:
                    print(f"merge-when-checks-pass: {check['name']} is {check['bucket']}", file=sys.stderr)
            return 1
        if attempt + 1 < attempts:
            sleep(interval)
    print("merge-when-checks-pass: the checks did not finish in time", file=sys.stderr)
    return 1


def main(argv):
    pull_request, head, own = argv

    def read():
        result = subprocess.run(
            ["gh", "pr", "checks", pull_request, "--json", "name,bucket"],
            capture_output=True, text=True, check=False)
        return json.loads(result.stdout) if result.stdout.strip() else []

    def merge():
        subprocess.run(
            ["gh", "pr", "merge", pull_request, "--merge", "--match-head-commit", head],
            check=True)

    return merge_when_checks_pass(read, merge, time.sleep, own, attempts=120)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
