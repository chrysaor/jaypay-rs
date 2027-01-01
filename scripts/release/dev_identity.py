import filecmp
import io
import os
import pathlib
import re
import shutil
import subprocess
import tarfile
import tempfile
import urllib.parse

import render_dev


class Incompatible(ValueError):
    pass


def snapshot(commit, target):
    if not re.fullmatch("[a-f0-9]{40}", commit):
        raise Incompatible("Dev compatibility needs a full Git commit")
    result = subprocess.run(["git", "archive", "--format=tar", commit, "deploy"], capture_output=True,
                            env={"PATH": os.environ["PATH"], "GIT_NO_LAZY_FETCH": "1", "GIT_NO_REPLACE_OBJECTS": "1"})
    if result.returncode:
        raise Incompatible(f"fetch commit {commit} before checking Dev compatibility")
    with tarfile.open(fileobj=io.BytesIO(result.stdout)) as archive:
        for member in archive:
            if not member.name.startswith(("deploy/charts/service/", "deploy/authorities/", "deploy/envs/dev/", "deploy/envs/development/")):
                continue
            path = target / member.name
            if ".." in pathlib.PurePosixPath(member.name).parts:
                raise Incompatible("invalid path in Dev chart snapshot")
            if member.isfile():
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(archive.extractfile(member).read())
            elif member.issym() and member.name == "deploy/charts/service/files/authorities":
                require(member.linkname == "../../../authorities", "service", "authority directory")
                path.parent.mkdir(parents=True, exist_ok=True)
                path.symlink_to(member.linkname)
    return target / "deploy"


def require(ok, name, what):
    if not ok:
        raise Incompatible(f"Dev {name}: check {what}")


def identity(deployment):
    name = deployment["metadata"]["name"]
    service = name.removesuffix("-jobs")
    template = deployment["spec"]["template"]
    pod = template["spec"]
    require(pod.get("serviceAccountName") == service, name, "service account")
    container, = [c for c in pod["containers"] if c["name"] == service]
    variables = {}
    for entry in container["env"]:
        key = entry["name"]
        if key == "SERVICE_IDENTITY" or re.fullmatch("SERVICE_[A-Z0-9_]+_URL", key):
            require(key not in variables and "value" in entry, name, "service environment")
            variables[key] = entry["value"]
    require(variables.pop("SERVICE_IDENTITY", None) == "proven", name, "SERVICE_IDENTITY")
    targets = {}
    for key, value in variables.items():
        try:
            require(isinstance(value, str) and not re.search(r"[\s\\?#]", value), name, key)
            url = urllib.parse.urlsplit(value)
            require(url.username is None, name, key)
            require(url.scheme in ("http", "https") and url.hostname and url.port != 0, name, key)
        except ValueError:
            raise Incompatible(f"Dev {name}: check {key} URL") from None
        port = url.port or (443 if url.scheme == "https" else 80)
        targets[key] = (url.scheme, url.hostname, port, url.path.removesuffix("/"))
    mounts = {m["name"]: m["mountPath"] for m in container.get("volumeMounts", []) if m.get("readOnly")}
    volumes = {v["name"]: v.get("projected", {}).get("sources", []) for v in pod.get("volumes", [])}
    account = template["metadata"].get("annotations", {}).get("jaypay.io/gateway-account")
    if name == service:
        require(account, name, "gatewayAccount")
        require(mounts.get("identity") == "/var/run/jaypay/identity" and volumes.get("identity"), name, "identity mount")
    tokens = [source["serviceAccountToken"] for source in volumes.get("service-tokens", [])]
    expected = {(host, host) for _, host, _, _ in targets.values()}
    require(len(tokens) == len(expected) and {(t["audience"], t["path"]) for t in tokens} == expected,
            name, "projected token audiences and paths")
    require(all(t.get("expirationSeconds") == 600 for t in tokens), name, "service token lifetime")
    if expected:
        require(mounts.get("service-tokens") == "/var/run/jaypay/service-tokens", name, "service token mount")
    return account, targets, volumes.get("identity")


def compare(rendered, names):
    def indexed(side):
        deployments = rendered[side]
        result = {item["metadata"]["name"]: item for item in deployments}
        require(len(result) == len(deployments), "service", "duplicate deployments")
        return result

    expected, actual = indexed("expected"), indexed("actual")
    for name in sorted(set(names) | expected.keys() | actual.keys()):
        require(name in expected and name in actual, name, "service and job deployments")
        account, targets, discovery = identity(expected[name])
        found, destinations, sources = identity(actual[name])
        require(discovery == sources, name, "identity projection")
        require(account == found, name, "gatewayAccount")
        require(targets == destinations, name, "service destinations and audiences")


def check(env_dir, commit, revision, proposed):
    build = pathlib.Path.cwd() / "build"
    build.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=build) as temporary:
        root = pathlib.Path(temporary) / "input"
        expected = snapshot(commit, root / "expected")
        baseline = expected / "envs/dev"
        if not baseline.exists():
            baseline = expected / "envs/development"
        names = sorted(p.stem for p in (baseline / "service").glob("*-service.yaml"))
        for name in names:
            require((env_dir / "service" / f"{name}.yaml").is_file(), name, "missing service values")
        if "SERVICE_IDENTITY" not in (baseline / "service.yaml").read_text():
            template = expected / "charts/service/templates/deployment.yaml"
            require(not template.exists() or "SERVICE_IDENTITY" not in template.read_text(),
                    "candidate", "missing SERVICE_IDENTITY")
            return
        require(names, "candidate", "service inventory")
        original = (env_dir / "service.yaml").read_bytes()
        if commit == revision:
            actual = root / "actual/deploy"
            shutil.copytree(expected / "charts", actual / "charts", symlinks=True)
            if (expected / "authorities").is_dir():
                shutil.copytree(expected / "authorities", actual / "authorities")
        else:
            actual = snapshot(revision, root / "actual")
        values = actual / "envs/dev"
        (values / "service").mkdir(parents=True, exist_ok=True)
        (values / "service.yaml").write_text(proposed)
        for name in names:
            source = env_dir / "service" / f"{name}.yaml"
            require(not source.is_symlink(), name, "service values file")
            shutil.copyfile(source, values / "service" / source.name)
        if os.getuid() == 0:
            for path in [root, *root.rglob("*")]:
                if not path.is_symlink():
                    path.chmod(0o755 if path.is_dir() else 0o644)
        try:
            rendered = render_dev.render(root, names)
        except ValueError as error:
            raise Incompatible(str(error)) from None
        compare(rendered, names)
        require((env_dir / "service.yaml").read_bytes() == original, "service", "common values changed during rendering")
        for name in names:
            source = env_dir / "service" / f"{name}.yaml"
            require(filecmp.cmp(source, values / "service" / source.name, shallow=False),
                    name, "values changed during rendering, retry with a clean clone")
