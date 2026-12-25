import os
import sys
import time
import urllib.parse

from promotion import GitHub, PromotionError


REQUIRED = {
    "ci.yml": {"checks", "frontend", "backend", "selftest"},
    "security.yml": {"security", "npm"},
}
CANDIDATE = {"release.yml": {"version", "candidate"}}


class GateError(Exception):
    pass


def passed(api, workflow, branch, sha):
    query = urllib.parse.urlencode({"branch": branch, "head_sha": sha, "event": "push", "per_page": 2})
    runs = api(f"actions/workflows/{workflow}/runs?{query}")["workflow_runs"]
    if not runs:
        return None
    if len(runs) != 1:
        raise GateError(f"{workflow} has multiple pushes for {branch} at {sha}. Push a new commit.")
    run = runs[0]
    if run["head_branch"] != branch or run["head_sha"] != sha or run["event"] != "push":
        raise GateError(f"{workflow} reported another push")
    if run["status"] != "completed":
        return None
    if run["conclusion"] != "success":
        raise GateError(f"{workflow} run {run['id']} ended in {run['conclusion']}")
    jobs = api(f"actions/runs/{run['id']}/jobs?filter=latest&per_page=100")["jobs"]
    missing = (REQUIRED | CANDIDATE)[workflow] - {job["name"] for job in jobs if job["conclusion"] == "success"}
    if missing:
        raise GateError(f"{workflow} lacks successful jobs: {', '.join(sorted(missing))}")
    print(f"{workflow} passed for {branch} at {sha}: {run['html_url']}/attempts/{run['run_attempt']}", flush=True)
    return run


def wait(api, branch, sha, sleep, attempts=120):
    for attempt in range(attempts):
        results = [passed(api, workflow, branch, sha) for workflow in REQUIRED]
        if all(results):
            return
        if attempt + 1 < attempts:
            sleep(30)
    raise GateError(f"Timed out waiting for checks of {branch} at {sha}")


if __name__ == "__main__":
    github = GitHub(os.environ["GITHUB_REPOSITORY"])
    try:
        wait(lambda path: github.api(f"repos/{github.repository}/{path}"),
             os.environ["GITHUB_REF_NAME"], os.environ["GITHUB_SHA"], time.sleep)
    except (GateError, PromotionError) as error:
        sys.exit(str(error))
