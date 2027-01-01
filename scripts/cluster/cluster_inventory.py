import json
from pathlib import Path
import sys

from gitops_parity import application_paths, snapshot


def expected(clone, env, charts, chart_repo, values_repo, branch):
    revision, files = snapshot(clone, "HEAD", [env])
    paths = application_paths(files, env)
    policies = {name for name, chart in paths.items() if chart == "deploy/charts/admission-policy"}
    if policies != {f"{env}-pods"}:
        raise ValueError(f"{env} requires exactly one admission-policy release at admission-policy/pods.yaml")
    sources = [[chart_repo, charts], [values_repo, branch]]
    return {name: {"chart": path, "sources": sources, "revisions": [charts, revision]}
            for name, path in paths.items()}


def matches(app, name, expected, cluster):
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
    if group == "admission-policy":
        options = {"releaseName": release, "valueFiles": values}
        if env == "platform":
            options["parameters"] = [{"name": "clusterEnvironment", "value": cluster, "forceString": True}]
        if helm != options or spec.get("destination") != {"namespace": env, "server": "https://kubernetes.default.svc"}:
            return False
        if set(sources[0]) != {"repoURL", "targetRevision", "path", "helm"} or set(sources[1]) != {"repoURL", "targetRevision", "ref"}:
            return False
    status = app.get("status") or {}
    sync = status.get("sync") or {}
    return (spec.get("project") == env and helm.get("releaseName") == release and
            helm.get("valueFiles") == values and sync.get("revisions") == expected["revisions"] and
            sync.get("status") == "Synced" and (status.get("health") or {}).get("status") == "Healthy" and
            not app["metadata"].get("deletionTimestamp"))


def converged(state, *arguments):
    stages = dict((arg if "=" in arg else f"{arg}=tracking").split("=", 1) for arg in arguments)
    if set(stages) not in ({"platform", "dev"}, {"platform", "prod"}):
        raise ValueError("expected platform and one workload environment")
    cluster = next(env for env in stages if env != "platform")
    wanted = {}
    for env, stage in stages.items():
        if stage not in ("policy", "pinned", "tracking"):
            raise ValueError("unknown handover stage")
        entries = json.loads((Path(state) / f"{env}-expected.json").read_text())
        for name, entry in entries.items():
            if stage == "policy" and name != f"{env}-pods":
                continue
            if stage != "tracking":
                entry["sources"][1][1] = entry["revisions"][1]
            wanted[name] = entry
    if len({entry["revisions"][1] for entry in wanted.values()}) != 1:
        raise ValueError("both sets must use the same environment commit")
    apps = json.load(sys.stdin)["items"]
    ready = set()
    for app in apps:
        name = app["metadata"]["name"]
        if name in wanted and matches(app, name, wanted[name], cluster):
            ready.add(name)
    print(f"{len(ready)} of {len(wanted)} applications of {' '.join(stages)} synced and healthy, {len(apps)} generated")
    return len(apps) == len(ready) == len(wanted)


if __name__ == "__main__":
    try:
        if sys.argv[1] == "expected":
            print(json.dumps(expected(*sys.argv[2:])))
        elif sys.argv[1] in ("converged", "stage"):
            sys.exit(0 if converged(*sys.argv[2:]) else 1)
        else:
            raise ValueError("unknown inventory command")
    except ValueError as error:
        raise SystemExit(str(error)) from None
