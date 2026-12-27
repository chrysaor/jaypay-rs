#!/usr/bin/env python3
import math
import re

from workload import pod_template

POSTGRES = "postgres"
DEFAULT_MAX = 100
DEFAULT_POOL = 10
RESERVED = 3
SURGE = 0.25
SETTING = re.compile(r"^max_connections=(\d+)$")
WITHOUT_JIT = "jit=off"
ON_POSTGRES = re.compile(rf"^postgres://[^/]*@{POSTGRES}[:/]")
OUTSIDE_THE_POOL = {"money-service": 1}
ONE_CONNECTION = 1


def max_connections(args):
    return next((int(found.group(1)) for found in map(SETTING.match, args) if found), DEFAULT_MAX)


def pool_of(name, env):
    if ON_POSTGRES.match(env.get("DATABASE_URL", "")):
        return (int(env.get("DATABASE_POOL_SIZE", DEFAULT_POOL)) + int(env.get("DATABASE_RECONCILIATION_POOL_SIZE", 0))
                + OUTSIDE_THE_POOL.get(name, 0))
    return int(env.get("KC_DB_POOL_MAX_SIZE", 0))


def pods_of(kind, replicas):
    return replicas + (math.ceil(replicas * SURGE) if kind == "Deployment" else 0)


def workloads(manifests):
    for manifest in manifests:
        if manifest.get("kind") in ("Deployment", "StatefulSet", "Job", "CronJob"):
            for container in pod_template(manifest)["spec"]["containers"]:
                yield manifest["kind"], manifest["metadata"]["name"], manifest["spec"].get("replicas", 1), container


def held(manifests):
    pools = {}
    for kind, name, replicas, container in workloads(manifests):
        pool = pool_of(name, {entry["name"]: entry.get("value", "") for entry in container.get("env") or []})
        if pool:
            pools[name] = pools.get(name, 0) + (ONE_CONNECTION if kind in ("Job", "CronJob") else pool * pods_of(kind, replicas))
    return pools


def too_many(maximum, pools):
    total = sum(pools.values())
    if not pools or total + RESERVED <= maximum:
        return []
    left = max(maximum - total, 0)
    return [f"{POSTGRES}: max_connections is {maximum}, and {len(pools)} workloads can hold {total} connections while a rollout "
            f"runs the old and the new pod of a service together, which leaves {left or 'none'} of the {RESERVED} that PostgreSQL "
            f"keeps for a superuser"]


def compiled(args):
    if WITHOUT_JIT in args:
        return []
    return [f"{POSTGRES}: runs with JIT, and a backend that compiled one query keeps its memory, add -c {WITHOUT_JIT}"]


def problems(manifests):
    args = next((container.get("args", []) for kind, name, _, container in workloads(manifests)
                 if kind == "StatefulSet" and name == POSTGRES), None)
    return [] if args is None else too_many(max_connections(args), held(manifests)) + compiled(args)


def compose_problems(services):
    if POSTGRES not in services:
        return []
    command = service_command(services[POSTGRES])
    return too_many(max_connections(command), compose_held(services)) + compiled(command)


def compose_held(services):
    pools = {}
    for name, service in services.items():
        env = service.get("environment") or {}
        pool = pool_of(name, env)
        if pool and service.get("restart") == "no":
            pools[name] = ONE_CONNECTION
        elif pool:
            pools[name] = pool * pods_of("Deployment" if "DATABASE_URL" in env else "StatefulSet", 1)
    return pools


def service_command(service):
    command = service.get("command") or []
    return command if isinstance(command, list) else command.split()
