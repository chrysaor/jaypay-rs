import json
from pathlib import Path
import sys

from gitops_parity import application_paths, snapshot


def expected(clone, env, charts, chart_repo, values_repo, branch):
    revision, files = snapshot(clone, "HEAD", [env])
    sources = [[chart_repo, charts], [values_repo, branch]]
    return {name: {"chart": path, "sources": sources, "revisions": [charts, revision]}
            for name, path in application_paths(files, env).items()}


def matches(app, name, expected):
    chart = expected["chart"]
    env, release = name.split("-", 1)
    group = chart.rsplit("/", 1)[1]
    values = [f"$values/{env}/{group}.yaml", f"$values/{env}/{group}/{release}.yaml"]
    spec = app.get("spec") or {}
    sources = spec.get("sources") or []
    if len(sources) != 2 or sources[0].get("path") != chart or sources[1].get("ref") != "values":
        return False
    if [[source.get("repoURL"), source.get("targetRevision")] for source in sources] != expected["sources"]:
        return False
    helm = sources[0].get("helm") or {}
    status = app.get("status") or {}
    sync = status.get("sync") or {}
    return (spec.get("project") == env and helm.get("releaseName") == release and
            helm.get("valueFiles") == values and sync.get("revisions") == expected["revisions"] and
            sync.get("status") == "Synced" and (status.get("health") or {}).get("status") == "Healthy" and
            not app["metadata"].get("deletionTimestamp"))


def converged(state, *envs):
    wanted = {}
    for env in envs:
        wanted.update(json.loads((Path(state) / f"{env}-expected.json").read_text()))
    apps = json.load(sys.stdin)["items"]
    ready = set()
    for app in apps:
        name = app["metadata"]["name"]
        if name in wanted and matches(app, name, wanted[name]):
            ready.add(name)
    print(f"{len(ready)} of {len(wanted)} applications of {' '.join(envs)} synced and healthy, {len(apps)} generated")
    return len(apps) == len(ready) == len(wanted)


if __name__ == "__main__":
    try:
        if sys.argv[1] == "expected":
            print(json.dumps(expected(*sys.argv[2:])))
        else:
            sys.exit(0 if converged(*sys.argv[2:]) else 1)
    except ValueError as error:
        raise SystemExit(str(error)) from None
