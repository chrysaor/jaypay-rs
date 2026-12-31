import json
import re

ISSUER = "compose-identity"
GATEWAY = "gateway"
MODE = "SERVICE_IDENTITY"
PLAN = "infra/docker/compose-identity/plan.json"
SOURCE = "backend/libs/compose-identity/src/main.rs"
PLAN_TARGET = "/run/jaypay/plan.json"
WRITTEN_AT = "/run/jaypay"
READ_AT = "/var/run/jaypay"
STATE = "identity-state"
JOBS = "-jobs"
DESTINATION = re.compile(r"SERVICE_[A-Z0-9_]+_URL")


def mode(service):
    return (service.get("environment") or {}).get(MODE)


def receivers(services):
    return sorted(name for name in services if name.endswith("-service"))


def destinations(name, service, known):
    found, problems = set(), []
    for key, value in sorted((service.get("environment") or {}).items()):
        if not DESTINATION.fullmatch(key):
            continue
        target = re.fullmatch(r"http://([a-z0-9-]+):8080", value or "")
        if target and target[1] in known:
            found.add(target[1])
        else:
            problems.append(f"{name}: {key} is {value or 'empty'}, not http://<a service of compose.yaml>:8080")
    return sorted(found), problems


def plan(services):
    known = receivers(services)
    planned = {GATEWAY: known}
    for name, service in sorted(services.items()):
        if mode(service) == "proven":
            planned[name] = destinations(name, service, known)[0]
    return planned


def written(planned):
    return json.dumps(planned, indent=2, sort_keys=True) + "\n"


def known(source):
    bodies = re.findall(r"fn known_(?:service|workload)\(.*?\n}\n", source, re.DOTALL)
    return {name for body in bodies for name in re.findall(r'"([a-z0-9-]+)"', body)} - {JOBS}


def volumes(service):
    return [volume for volume in service.get("volumes") or [] if volume.get("type") == "volume"]


def problems(services, planned, local, issuer_source):
    found = []
    expected = plan(services)
    for name, service in sorted(services.items()):
        found += destinations(name, service, expected[GATEWAY])[1]
        here = mode(service)
        if name.removesuffix(JOBS).endswith("-service") and here != "proven":
            found.append(f"{name}: {MODE} is {here or 'not set'} in compose.yaml, and a service of the default Compose stack takes no name without its proof")
        elif name in local and here != local[name]:
            found.append(f"{name}: {MODE} is {here or 'not set'} in compose.yaml and {local[name] or 'not set'} in deploy/envs/local")
    if found:
        return found
    if planned != expected:
        found += [f"{PLAN} differs from the destinations compose.yaml names, run make identity-plan. It must be: {json.dumps(expected, sort_keys=True)}"]
    names = known(issuer_source)
    for name in sorted(expected):
        if name != GATEWAY and name.removesuffix(JOBS) not in names:
            found.append(f"{name}: {SOURCE} does not know it, so the issuer refuses the plan")
    issuer = services.get(ISSUER)
    if issuer is None:
        return found + [f"compose.yaml runs no {ISSUER}, so no workload gets a token"]
    if issuer.get("ports"):
        found.append(f"{ISSUER}: publishes a port, and the issuer answers only inside the Compose network")
    if [config.get("target") for config in issuer.get("configs") or []] != [PLAN_TARGET]:
        found.append(f"{ISSUER}: must read the plan at {PLAN_TARGET}")
    writes = {volume.get("source"): volume.get("target") for volume in volumes(issuer)}
    for volume, target in [(STATE, f"{WRITTEN_AT}/state"), *((f"identity-{name}", f"{WRITTEN_AT}/{name}") for name in sorted(expected))]:
        if writes.pop(volume, None) != target:
            found.append(f"{ISSUER}: must mount {volume} at {target}")
    for volume in sorted(writes):
        found.append(f"{ISSUER}: mounts {volume}, which no workload of the plan reads")
    for name, service in sorted(services.items()):
        if name == ISSUER:
            continue
        own = f"identity-{name}"
        mounted = {volume.get("source"): volume for volume in volumes(service)}
        for volume in sorted(mounted):
            if volume.startswith("identity-") and volume != own:
                found.append(f"{name}: mounts {volume}, the credentials of another workload")
        if name not in expected:
            if own in mounted:
                found.append(f"{name}: mounts {own}, and the plan gives it no credentials")
            continue
        mount = mounted.get(own) or {}
        if mount.get("target") != READ_AT or mount.get("read_only") is not True or (mount.get("volume") or {}).get("nocopy") is not True:
            found.append(f"{name}: must mount {own} at {READ_AT}, read-only and without a copy of the image")
        if ((service.get("depends_on") or {}).get(ISSUER) or {}).get("condition") != "service_healthy":
            found.append(f"{name}: must start after {ISSUER} is healthy")
    return found
