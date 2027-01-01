import json
import sys


def stage(obj, env, repo, commit, branch):
    metadata = obj["metadata"]
    spec = obj["spec"]
    matrix, = spec["generators"]
    index, inputs = matrix["matrix"]["generators"]
    revision = index["git"]["revision"]
    if (metadata["name"] != env or metadata.get("deletionTimestamp") or
            spec.get("syncPolicy", {}).get("applicationsSync") != "create-update" or
            revision not in (commit, branch)):
        raise ValueError("unexpected set")

    def selector(item):
        git = item["git"]
        entry, = git["files"]
        if git["repoURL"] != repo or git["revision"] != revision or entry.get("exclude"):
            raise ValueError("unexpected source")
        return entry["path"]

    if selector(index) == f"{env}/charts.yaml":
        path = selector(inputs)
        if path == f"{env}/admission-policy/pods.yaml" and revision == commit:
            return "policy"
        if path == f"{env}/*/*.yaml":
            return "pinned" if revision == commit else "tracking"
    raise ValueError("unexpected selector")


if __name__ == "__main__":
    try:
        data = sys.stdin.read().strip()
        print(stage(json.loads(data), *sys.argv[1:]) if data else "missing")
    except (KeyError, ValueError, TypeError, AttributeError):
        raise SystemExit(f"cannot resume {sys.argv[1]} ApplicationSet, check its revision, selectors and deletion policy") from None
