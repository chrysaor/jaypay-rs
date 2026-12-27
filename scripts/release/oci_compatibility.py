import base64
import json
import os
import re
import shutil
import tempfile
from pathlib import Path
import subprocess
import sys

import dev_identity


def docker_env():
    allowed = ("HOME", "PATH", "DOCKER_CONTEXT", "DOCKER_HOST", "DOCKER_CONFIG", "DOCKER_CERT_PATH", "DOCKER_TLS_VERIFY")
    return {key: os.environ[key] for key in allowed if key in os.environ}


def readable(root):
    for path in [root, *root.rglob("*")]:
        if not path.is_symlink():
            path.chmod(0o755 if path.is_dir() else 0o644)


def inventory(built, values):
    names = {name for name in built if name.endswith("-service")}
    mismatch = names.symmetric_difference(values)
    if not names or mismatch:
        raise ValueError("unexpected Dev service inventory " + ", ".join(sorted(mismatch)))
    return sorted(names)


def compare(expected, actual, names):
    def index(objects):
        result = {}
        for obj in objects:
            metadata = obj["metadata"]
            key = (obj["apiVersion"].split("/")[0] if "/" in obj["apiVersion"] else "",
                   obj["kind"], metadata.get("namespace", ""), metadata["name"])
            if key in result:
                raise ValueError("duplicate object in service render")
            result[key] = json.dumps(obj, sort_keys=True, allow_nan=False)
        return result

    if not names or index(expected) != index(actual):
        raise ValueError("packaged service objects differ from the Git chart")
    deployments = {side: [obj for obj in objects if obj["kind"] == "Deployment"]
                   for side, objects in (("expected", expected), ("actual", actual))}
    allowed = set(names) | {name + "-jobs" for name in names}
    if any(obj["metadata"]["name"] not in allowed for obj in deployments["expected"]):
        raise ValueError("unexpected Deployment in service chart")
    dev_identity.compare(deployments, names)


def render(root, names):
    image, = re.findall(r"^HELM_IMAGE=(alpine/helm:[\w.-]+@sha256:[0-9a-f]{64})$",
                        Path("scripts/verify/verify.sh").read_text(), re.MULTILINE)
    subprocess.run(["scripts/verify/pull-image.sh", image], check=True, env=docker_env())
    command = [
        "docker", "run", "--rm", "-i", "--pull=never", "--network", "none", "--read-only",
        "--user", "65534:65534", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
        "--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=64m", "-e", "HOME=/tmp",
        "--mount", f"type=bind,src={root.resolve()},dst=/deploy,readonly",
        "--entrypoint", "sh", image, "-s", "--", *names,
    ]
    result = subprocess.run(command, input=Path("scripts/release/package-compare.sh").read_bytes(),
                            stdout=subprocess.PIPE, timeout=120, check=True, env=docker_env())
    return result.stdout


def services():
    built = subprocess.check_output([sys.executable, "scripts/verify/service_images.py", "built"], text=True,
                                    env={"PATH": os.environ["PATH"]})
    names = inventory(built.split(), [path.stem for path in Path("deploy/envs/dev/service").glob("*-service.yaml")])
    Path("build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="build") as directory:
        root = Path(directory) / "deploy"
        for folder in ("charts/service", "authorities", "envs/dev/service"):
            shutil.copytree(Path("deploy") / folder, root / folder, symlinks=True)
        shutil.copyfile("deploy/envs/dev/service.yaml", root / "envs/dev/service.yaml")
        readable(root)
        lines = iter(render(root, names).splitlines())
    package = base64.b64decode(next(lines), validate=True)
    count = 0
    for name in names:
        expected, actual = [json.loads(next(lines))["objects"] for _ in range(2)]
        compare(expected, actual, [name])
        count += len(actual)
        yield name, expected, actual, package
    if next(lines, None) is not None:
        raise ValueError("unexpected service render count")
    print(f"Git and packaged charts agree on {count} objects for {len(names)} Dev services")
