import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

import dev_identity
from oci_compatibility import docker_env, readable
from readiness_platform import check_platform
from readiness_settlement import check_settlement


DEPENDENCIES = ("dev/dependency.yaml", "dev/dependency/databases.yaml", "dev/dependency/settlement-clickhouse.yaml")


PLATFORM = ("platform/dependency.yaml", "platform/dependency/prometheus.yaml",
            "platform/dependency/alertmanager.yaml", "platform/network-policy.yaml",
            "platform/network-policy/calls.yaml")


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args], stderr=subprocess.DEVNULL,
                                   env={"PATH": os.environ["PATH"], "GIT_NO_LAZY_FETCH": "1", "GIT_NO_REPLACE_OBJECTS": "1"}, timeout=60)


def stage(repo, commit, root, paths, candidate=False):
    obsolete = False
    links = {"prometheus", "alertmanager", "postgres", "settlement-clickhouse", "authorities"}
    data = git(repo, "archive", "--format=tar", commit, "--", *paths)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for member in archive:
            path = Path(member.name)
            if path.is_absolute() or ".." in path.parts:
                raise ValueError("unsafe snapshot path")
            if member.isdir():
                continue
            if candidate and member.issym() and path.parent == Path("deploy/charts/dependency/files"):
                if path.name in links:
                    expected = "../../../authorities" if path.name == "authorities" else f"../../../../infra/docker/{path.name}"
                    if member.linkname != expected:
                        raise ValueError("unexpected chart files link")
                    links.remove(path.name)
                continue
            if not member.isfile():
                raise ValueError("expected regular chart and values files")
            if not candidate:
                if path.parts[0] == "platform":
                    if b"scrapeNamespaces" in archive.extractfile(member).read():
                        obsolete = True
                    if path.parent == Path("platform/network-policy") and path.suffix == ".yaml" and member.name not in PLATFORM:
                        raise ValueError("unexpected platform network-policy file")
                if member.name not in (*PLATFORM, *DEPENDENCIES) and not re.fullmatch(r"dev/service(?:/[a-z0-9-]+-service)?\.yaml", member.name):
                    continue
            if candidate and path.parts[:2] == ("infra", "docker"):
                path = Path("deploy/charts/dependency/files") / path.relative_to("infra/docker")
            if candidate and path.parts[:2] == ("deploy", "authorities"):
                path = Path("deploy/charts/dependency/files/authorities") / path.name
            target = root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(archive.extractfile(member).read())
    if candidate and links:
        raise ValueError("missing chart files link")
    return obsolete


def check_schema(schema):
    if "dev" not in schema["properties"].get("clusterEnvironment", {}).get("enum", []):
        raise ValueError("candidate chart needs clusterEnvironment support for Dev")


def problems(root, names, obsolete=False):
    issues = []
    for path in (*PLATFORM, *DEPENDENCIES, "dev/service.yaml"):
        if not (root / path).is_file():
            issues.append(f"missing {path}")
    actual = {path.stem for path in (root / "dev/service").glob("*-service.yaml")}
    for name in sorted(set(names) - actual):
        issues.append(f"missing Dev service {name}")
    if actual - set(names):
        issues.append("unexpected Dev service")
    if obsolete:
        issues.append("remove obsolete platform scrapeNamespaces")
    common = root / "dev/service.yaml"
    if common.is_file() and "SERVICE_IDENTITY" not in common.read_text():
        issues.append("missing Dev SERVICE_IDENTITY")
    return issues


def render(root):
    image, = re.findall(r"^HELM_IMAGE=(alpine/helm:[\w.-]+@sha256:[0-9a-f]{64})$",
                        Path("scripts/verify/verify.sh").read_text(), re.MULTILINE)
    command = [
        "docker", "run", "--rm", "--pull=never", "--network", "none", "--read-only", "-i",
        "--user", "65534:65534", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
        "--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=64m", "-e", "HOME=/tmp", "--log-driver", "none",
        "--mount", f"type=bind,src={root.resolve()},dst=/input,readonly", "--entrypoint", "sh", image, "-s",
    ]
    readable(root)
    result = subprocess.run(command, env=docker_env(), input=Path("scripts/release/render-readiness.sh").read_bytes(),
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=120)
    if result.returncode:
        raise ValueError("cannot render platform or settlement dependencies, check values, Docker and cached Helm")
    return json.loads(result.stdout)


def check(root, repo, candidate, revision):
    obsolete = stage(repo, revision, root, ["dev", "platform"])
    stage(".", candidate, root, ["deploy/charts/dependency", "deploy/charts/network-policy",
                                 "infra/docker/prometheus", "infra/docker/alertmanager", "deploy/authorities",
                                 "infra/docker/postgres/create-databases.sh", "infra/docker/postgres/initdb.d/01-databases.sql",
                                 "infra/docker/settlement-clickhouse/config.d/settlement.xml",
                                 "infra/docker/settlement-clickhouse/users.d/settlement.xml"], candidate=True)
    for chart in ("dependency", "network-policy"):
        check_schema(json.loads((root / "deploy/charts" / chart / "values.schema.json").read_text()))
    inventory = git(".", "ls-tree", "--name-only", candidate + ":deploy/envs/dev/service").decode().splitlines()
    names = sorted(Path(item).stem for item in inventory if item.endswith("-service.yaml"))
    if not names or "wallet-service" not in names:
        raise ValueError("candidate lacks the Dev service inventory")
    issues = problems(root, names, obsolete)
    if issues:
        raise ValueError(", ".join(issues))
    dev_identity.check(root / "dev", candidate, candidate, (root / "dev/service.yaml").read_text())
    objects = render(root)
    check_platform(objects["platform"])
    check_settlement(objects["settlement"])


def main():
    repo = os.environ.get("PARITY_REPO")
    if not repo:
        raise ValueError("set PARITY_REPO to the local environment clone")
    candidate = git(".", "rev-parse", "--verify", "HEAD^{commit}").decode().strip()
    revision = os.environ.get("PARITY_CANDIDATE")
    if revision is None:
        revision = git(repo, "rev-parse", "--verify", "refs/remotes/origin/main^{commit}").decode().strip()
    elif not re.fullmatch("[0-9a-f]{40}", revision) or git(repo, "cat-file", "-t", revision).strip() != b"commit":
        raise ValueError("PARITY_CANDIDATE must be a full environment commit")
    print(f"Dev compatibility only, candidate {candidate} and environment {revision}", flush=True)
    Path("build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="build") as directory:
        check(Path(directory) / "input", repo, candidate, revision)
    print("Dev service identities, settlement database settings and platform alert routing match the candidate")


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, tarfile.TarError, TypeError, KeyError, AttributeError,
            json.JSONDecodeError, UnicodeError):
        raise SystemExit("Dev compatibility failed, check the local commits, files and renderer") from None
    except ValueError as error:
        raise SystemExit(f"Dev compatibility failed: {error}") from None
