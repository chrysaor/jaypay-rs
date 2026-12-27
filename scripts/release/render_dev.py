import json
import os
from pathlib import Path
import re
import subprocess


SCRIPTS = Path(__file__).resolve().parent.parent


def render(root: Path, names: list[str]) -> dict[str, list[dict]]:
    if not names or any(not re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,51}[a-z0-9])?", name) for name in names):
        raise ValueError("invalid dev workload name")
    name = names[0]
    try:
        verify = (SCRIPTS / "verify/verify.sh").read_text()
        image, = re.findall(r"^HELM_IMAGE=(alpine/helm:[\w.-]+@sha256:[0-9a-f]{64})$", verify, re.MULTILINE)
        command = [
            "docker", "run", "--rm", "-i", "--pull=never", "--network", "none", "--read-only",
            "--user", f"{os.getuid() or 65534}:{os.getgid() or 65534}", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--log-driver", "none",
            "--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=64m", "-e", "HOME=/tmp",
            "--mount", f"type=bind,src={root.resolve(strict=True)},dst=/input,readonly",
            "--entrypoint", "sh", image, "-s", "--", *names,
        ]
        env = {key: os.environ[key] for key in ("HOME", "PATH", "DOCKER_CONTEXT", "DOCKER_HOST") if key in os.environ}
        result = subprocess.run(command, env=env, input=(SCRIPTS / "release/render-dev.sh").read_bytes(),
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=120)
        lines = iter(result.stdout.splitlines())
        rendered = {"expected": [], "actual": []}
        for deployments in rendered.values():
            for name in names:
                objects = json.loads(next(lines))["deployments"]
                found = sorted(obj["metadata"]["name"] for obj in objects)
                if found not in ([name], [name, f"{name}-jobs"]) or any(obj["kind"] != "Deployment" for obj in objects):
                    raise ValueError
                deployments.extend(objects)
        if result.returncode or next(lines, None) is not None:
            raise ValueError
        return rendered
    except (OSError, subprocess.SubprocessError, ValueError, StopIteration, KeyError, TypeError):
        raise ValueError(f"cannot render Dev Deployments for {name}. Check the values, Docker and the cached Helm image") from None
