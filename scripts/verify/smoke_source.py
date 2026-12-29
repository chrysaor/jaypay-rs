from datetime import datetime, timedelta, timezone
import json
import os
import re
import subprocess


WORKFLOW = ".github/workflows/smoke.yml"


def select(runs, artifacts, key, now, repo_id, workflow_id, ancestor):
    if not re.fullmatch("[0-9a-f]{64}", key):
        return None
    eligible = []
    for run in runs:
        try:
            number = run["id"]
            sha = run["head_sha"]
            created = datetime.fromisoformat(run["created_at"].replace("Z", "+00:00"))
            if not (type(number) is int and number > 0 and run["workflow_id"] == workflow_id
                    and run["path"] == WORKFLOW and run["event"] == "push" and run["head_branch"] == "main"
                    and run["status"] == "completed" and run["conclusion"] == "success"
                    and run["run_attempt"] == 1 and run["repository"]["id"] == repo_id
                    and run["head_repository"]["id"] == repo_id and re.fullmatch("[0-9a-f]{40}", sha)
                    and now - timedelta(days=1) < created <= now):
                continue
            name = f"smoke-deps-{key}-{number}-1"
            artifact, = [a for a in artifacts if a["name"] == name and a["workflow_run"]["id"] == number]
            source = artifact["workflow_run"]
            if (source["repository_id"] == source["head_repository_id"] == repo_id
                    and source["head_branch"] == "main" and source["head_sha"] == sha
                    and artifact["expired"] is False and datetime.fromisoformat(artifact["expires_at"].replace("Z", "+00:00")) > now
                    and re.fullmatch("sha256:[0-9a-f]{64}", artifact["digest"])
                    and type(artifact["id"]) is int and artifact["id"] > 0):
                eligible.append((created, number, artifact["id"], sha))
        except (AttributeError, KeyError, ValueError, TypeError):
            continue
    for _, number, artifact_id, sha in sorted(eligible, reverse=True):
        if ancestor(sha):
            return number, artifact_id
    return None


def api(path):
    result = subprocess.run(["gh", "api", f"repos/chrysaor/jaypay-rs/actions/{path}"],
                            capture_output=True, check=True, timeout=6)
    return json.loads(result.stdout)


def ancestor(sha):
    result = subprocess.run(["git", "merge-base", "--is-ancestor", sha, os.environ["GITHUB_SHA"]],
                            env={"PATH": os.environ["PATH"]}, capture_output=True, timeout=3)
    return result.returncode == 0


def lookup():
    workflow = api("workflows/smoke.yml")
    if workflow["path"] != WORKFLOW:
        return None
    runs = api("workflows/smoke.yml/runs?branch=main&event=push&status=success&per_page=100")
    artifacts = api("artifacts?per_page=100")
    key = os.environ["KEY"]
    repo_id = int(os.environ["GITHUB_REPOSITORY_ID"])
    now = datetime.now(timezone.utc)
    source = select(runs["workflow_runs"], artifacts["artifacts"], key, now, repo_id, workflow["id"], ancestor)
    if source:
        run_id, _ = source
        listing = api(f"runs/{run_id}/artifacts?per_page=100")
        run = api(f"runs/{run_id}")
        if listing["total_count"] == len(listing["artifacts"]) and source == select(
                [run], listing["artifacts"], key, datetime.now(timezone.utc), repo_id, workflow["id"], ancestor):
            return source
    return None


if __name__ == "__main__":
    try:
        result = lookup()
    except (KeyError, TypeError, ValueError, OSError, subprocess.SubprocessError):
        result = None
    if result:
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"run={result[0]}", f"artifact={result[1]}", sep="\n", file=output)
    else:
        print("No verified Smoke dependency artifact available")
