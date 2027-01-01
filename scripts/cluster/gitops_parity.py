import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


GROUPS = ("dev", "platform")
FIXTURES = Path("scripts/cluster/argocd-parity")


def compare(current, candidate):
    def index(items):
        kinds = {item["kind"]: item for item in items}
        if len(items) != 2 or set(kinds) != {"AppProject", "ApplicationSet"}:
            raise ValueError("expected one AppProject and one ApplicationSet")
        return kinds

    def check(left, right, path):
        if type(left) is type(right):
            if isinstance(left, dict):
                for key in sorted(left.keys() | right.keys()):
                    if key not in left or key not in right:
                        raise ValueError(f"field mismatch at {path}.{key}")
                    check(left[key], right[key], f"{path}.{key}")
                return
            if isinstance(left, list) and len(left) == len(right):
                for i, (one, two) in enumerate(zip(left, right)):
                    check(one, two, f"{path}[{i}]")
                return
            if not isinstance(left, list) and left == right:
                return
        raise ValueError(f"rule mismatch at {path}")

    check(index(current), index(candidate), "resources")


def application_paths(files, env):
    paths = set(files)
    if f"{env}/charts.yaml" not in paths:
        raise ValueError(f"{env} needs charts.yaml")
    names = {}
    for path in paths:
        parts = path.split("/")
        if len(parts) != 3 or parts[0] != env or not path.endswith(".yaml"):
            continue
        if f"{env}/{parts[1]}.yaml" not in paths:
            raise ValueError(f"{env} missing shared values")
        name = f"{env}-{parts[2][:-5]}"
        if name in names:
            raise ValueError(f"{env} duplicate application name")
        names[name] = f"deploy/charts/{parts[1]}"
    if not names:
        raise ValueError(f"{env} has no applications")
    return names


def inventory(files, env):
    return sorted(application_paths(files, env))


def compare_inventory(current, proposed, env):
    before = application_paths(current, env)
    after = application_paths(proposed, env)
    if before != after:
        raise ValueError(f"{env} application paths changed, review additions, moves and removals before deployment")


def snapshot(repo, commit="refs/remotes/origin/main", groups=GROUPS):
    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args], text=True,
                                       env={"PATH": os.environ["PATH"], "GIT_NO_LAZY_FETCH": "1", "GIT_NO_REPLACE_OBJECTS": "1"})

    revision = git("rev-parse", "--verify", commit + "^{commit}").strip()
    entries = git("ls-tree", "-rz", revision, "--", *groups).split("\0")
    files = []
    for entry in filter(None, entries):
        mode, path = entry.split("\t", 1)
        if not mode.startswith("100"):
            raise ValueError("expected regular files in the environment tree")
        files.append(path)
    return revision, files


def check_documents(text):
    markers = [line for line in text.splitlines() if line.startswith(("---", "..."))]
    if markers != ["---"] or "\n---\n" not in text:
        raise ValueError("expected two candidate documents separated by a single --- line")


def render(root):
    image, = re.findall(r"^HELM_IMAGE=(alpine/helm:[\w.-]+@sha256:[0-9a-f]{64})$",
                        Path("scripts/verify/verify.sh").read_text(), re.MULTILINE)
    shutil.copytree("deploy/charts/gitops", root / "gitops", symlinks=True)
    for group in GROUPS:
        shutil.copyfile(f"deploy/envs/{group}/gitops.yaml", root / f"{group}.yaml")
        candidate = (FIXTURES / f"{group}.yaml.fixture").read_text()
        check_documents(candidate)
        (root / f"{group}.fixture").write_text(candidate)
    for path in [root, *root.rglob("*")]:
        if path.is_symlink():
            raise ValueError("unexpected link in chart")
        path.chmod(0o755 if path.is_dir() else 0o644)
    command = [
        "docker", "run", "--rm", "--pull=never", "--network", "none", "-i",
        "--read-only", "--user", "65534:65534", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
        "--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=32m", "-e", "HOME=/tmp",
        "--mount", f"type=bind,src={root.resolve()},dst=/input,readonly",
        "--entrypoint", "sh", image, "-s", "--", *GROUPS,
    ]
    allowed = ("PATH", "HOME", "DOCKER_CONTEXT", "DOCKER_HOST", "DOCKER_CONFIG", "DOCKER_CERT_PATH", "DOCKER_TLS_VERIFY")
    result = subprocess.run(command, env={key: os.environ[key] for key in allowed if key in os.environ},
                            input=(FIXTURES / "render.sh").read_bytes(), stdout=subprocess.PIPE, check=True, timeout=60)
    return json.loads(result.stdout)


def main():
    repo = os.environ.get("PARITY_REPO")
    if not repo:
        raise ValueError("set PARITY_REPO to a local clone of the environment repository")
    revision, files = snapshot(repo)
    candidate = os.environ.get("PARITY_CANDIDATE")
    if candidate is not None:
        if not re.fullmatch("[0-9a-f]{40}", candidate):
            raise ValueError("PARITY_CANDIDATE must be a full environment commit")
        resolved, proposed = snapshot(repo, candidate)
        if resolved != candidate:
            raise ValueError("PARITY_CANDIDATE must name the commit itself")
        for group in GROUPS:
            compare_inventory(files, proposed, group)
        revision, files = candidate, proposed
    Path("build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="build") as directory:
        rules = render(Path(directory) / "input")
    for group in GROUPS:
        compare(rules[group], rules[group + "-candidate"])
        names = inventory(files, group)
        print(f"{group} AppProject and ApplicationSet match, {len(names)} application names at {revision[:12]}")
    print("Read-only comparison. No Argo CD sync or cluster access.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"gitops parity failed: {error}") from None
