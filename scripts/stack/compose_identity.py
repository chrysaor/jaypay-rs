import hashlib
import json
import os
from pathlib import Path
from tempfile import NamedTemporaryFile
import re
import sys


ROOT = "/run/jaypay"
ISSUER = "compose-identity"


def overlay(services, receivers, project="jaypay-proven"):
    if not receivers or not receivers <= services.keys() or "gateway" not in services:
        raise ValueError("missing identity workload")
    plan = {"gateway": sorted(receivers)}
    for name, service in services.items():
        if name.removesuffix("-jobs") not in receivers:
            continue
        audiences = set()
        for key, value in service["environment"].items():
            if key.startswith("SERVICE_") and key.endswith("_URL"):
                target = re.fullmatch(r"http://([a-z0-9-]+):8080", value)
                if not target or target[1] not in receivers:
                    raise ValueError(f"invalid service destination in {name}")
                audiences.add(target[1])
        plan[name] = sorted(audiences)
    volumes = {"identity-state": {}}
    mounts = [f"identity-state:{ROOT}/state"]
    changes = {}
    for name in plan:
        volume = "identity-" + name
        volumes[volume] = {}
        mounts.append(f"{volume}:{ROOT}/{name}")
        changes[name] = {
            "depends_on": {ISSUER: {"condition": "service_healthy"}},
            "volumes": [dict(type="volume", source=volume, target="/var/run/jaypay",
                             read_only=True, volume=dict(nocopy=True))],
        }
        if name != "gateway":
            changes[name]["environment"] = {"SERVICE_IDENTITY": "proven"}
    changes[ISSUER] = {
        "build": {"context": "../../backend", "target": ISSUER},
        "user": "10001:10001",
        "read_only": True,
        "cap_drop": ["ALL"],
        "security_opt": ["no-new-privileges:true"],
        "restart": "unless-stopped",
        "mem_limit": "64m",
        "networks": {"default": {"aliases": ["kubernetes.default.svc"]}},
        "configs": [{"source": "identity-plan", "target": ROOT + "/plan.json"}],
        "volumes": mounts,
        "command": [ROOT, "0.0.0.0:443"],
        "healthcheck": {
            "test": ["CMD", "/issuer", "check", ROOT, "127.0.0.1:443"],
            "interval": "10s", "timeout": "3s", "start_period": "10s", "retries": 5,
        },
    }
    return dict(name=project, services=changes, volumes=volumes), plan


def public_file(content, directory):
    name = "identity-" + hashlib.sha256(content).hexdigest()
    with NamedTemporaryFile(dir=directory, delete=False) as output:
        output.write(content)
    os.chmod(output.name, 0o644)
    os.replace(output.name, directory / name)
    return {"file": "../../build/" + name}


def configure(config, plan, gateway, directory):
    controller = (Path(__file__).resolve().parents[2] / "infra/docker/gateway/envoy-gateway.yaml").read_bytes()
    config["configs"] = {
        "identity-plan": public_file(json.dumps(plan, sort_keys=True).encode(), directory),
        "identity-routes": public_file(gateway, directory),
        "identity-controller": public_file(controller + b"  enableLua: true\n", directory),
    }
    config["services"]["gateway"]["configs"] = [
        {"source": "identity-routes", "target": "/etc/envoy-gateway/config/gateway.yaml"},
        {"source": "identity-controller", "target": "/etc/envoy-gateway/envoy-gateway.yaml"},
    ]


if __name__ == "__main__":
    services = json.load(sys.stdin)["services"]
    receivers = {name for name in services if name.endswith("-service")}
    config, plan = overlay(services, receivers, *sys.argv[2:3])
    configure(config, plan, Path(sys.argv[1]).read_bytes(), Path("build"))
    print(json.dumps(config, indent=2))
