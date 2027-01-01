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


def transition(obj, env, repo, commit, branch, target):
    current = stage(obj, env, repo, commit, branch)
    values = obj["spec"]["template"]["spec"]["sources"][1]
    if (values.get("ref") != "values" or values.get("repoURL") != repo or
            values.get("targetRevision") != commit or not obj["metadata"]["uid"]):
        raise ValueError("unexpected values source or missing identity")
    operations = [{"op": "test", "path": "/metadata/uid", "value": obj["metadata"]["uid"]},
                  {"op": "test", "path": "/spec", "value": obj["spec"]}]
    generators = "/spec/generators/0/matrix/generators"
    if current == "policy" and target == "pinned":
        operations.append({"op": "replace", "path": generators + "/1/git/files/0/path", "value": f"{env}/*/*.yaml"})
    elif current == "pinned" and target == "tracking":
        for path in (generators + "/0/git/revision", generators + "/1/git/revision",
                     "/spec/template/spec/sources/1/targetRevision"):
            operations.append({"op": "replace", "path": path, "value": branch})
    else:
        raise ValueError("unexpected change of stage")
    return operations


if __name__ == "__main__":
    try:
        data = sys.stdin.read().strip()
        if len(sys.argv) == 6:
            print(json.dumps(transition(json.loads(data), *sys.argv[1:])))
        else:
            print(stage(json.loads(data), *sys.argv[1:]) if data else "missing")
    except (IndexError, KeyError, ValueError, TypeError, AttributeError):
        raise SystemExit(f"cannot resume {sys.argv[1]} ApplicationSet, check its revision, selectors and deletion policy") from None
