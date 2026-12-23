#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys

INTERPOLATION = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*)")
DEFAULTED = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*):?-")
WATCHED_DAYS = (("money-service", "CASH_STATEMENT_WATCHED_DAYS"), ("banking-service", "BANKING_STATEMENT_RECHECK_DAYS"))
WATCHED_DAYS_UNLESS_SET = "5"


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def compose_config(docker_dir):
    result = subprocess.run(
        ["docker", "compose", "config", "--no-interpolate", "--format", "json"],
        cwd=docker_dir, capture_output=True, text=True,
    )
    if result.returncode != 0:
        sys.exit(f"docker compose config failed:\n{result.stderr}")
    return json.loads(result.stdout)


def frontend_site(root):
    return set(INTERPOLATION.findall(read(os.path.join(root, "frontend", "site.conf.template"))))


def set_in_values(root, environment, service, key):
    path = os.path.join(root, "deploy", "envs", environment, "service", f"{service}.yaml")
    found = re.findall(rf"^\s+{key}:\s*[\"']?([^\"'\s#]+)", read(path), re.MULTILINE)
    return found[-1] if found else WATCHED_DAYS_UNLESS_SET


def watched_days(root, services):
    problems = []
    places = {"compose.yaml": lambda service, key: str((services[service].get("environment") or {}).get(key, WATCHED_DAYS_UNLESS_SET))}
    for environment in sorted(os.listdir(os.path.join(root, "deploy", "envs"))):
        if os.path.isdir(os.path.join(root, "deploy", "envs", environment, "service")):
            places[f"deploy/envs/{environment}"] = lambda service, key, environment=environment: set_in_values(root, environment, service, key)
    for place, value_of in places.items():
        (money, watched), (banking, rechecked) = WATCHED_DAYS
        if value_of(money, watched) != value_of(banking, rechecked):
            problems.append(f"{place}: {watched} of {money} is {value_of(money, watched)} "
                            f"but {rechecked} of {banking} is {value_of(banking, rechecked)}")
    return problems


def main():
    root = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else ".")
    docker_dir = os.path.join(root, "infra", "docker")
    problems = []

    example = {}
    for number, line in enumerate(read(os.path.join(docker_dir, ".env.example")).splitlines(), 1):
        if "=" not in line or line.lstrip().startswith("#"):
            problems.append(f".env.example:{number}: expected KEY=value, found {line!r}")
            continue
        example[line.split("=", 1)[0]] = line.split("=", 1)[1]

    compose = read(os.path.join(docker_dir, "compose.yaml"))
    used = set(INTERPOLATION.findall(compose))
    defaulted = set(DEFAULTED.findall(compose))
    seed = read(os.path.join(root, "scripts", "stack", "seed.py"))
    problems += [f"compose.yaml uses ${{{name}}} but .env.example has no {name}" for name in sorted(used - set(example) - defaulted)]
    problems += [f".env.example has {name} but neither compose.yaml nor scripts/stack/seed.py uses it"
                 for name in sorted(set(example) - used) if not re.search(rf"\b{name}\b", seed)]

    services = compose_config(docker_dir)["services"]
    problems += watched_days(root, services)
    for name, service in sorted(services.items()):
        if not (name.startswith("frontend-") and os.path.isdir(os.path.join(root, "frontend", "apps", name[9:]))):
            continue
        referenced = frontend_site(root)
        for key in sorted(service.get("environment") or {}):
            if key not in referenced:
                problems.append(f"{name}: {key} is passed but nothing in the site reads it")

    for problem in problems:
        print(problem)
    if problems:
        print(f"check-env: {len(problems)} problem(s)")
        sys.exit(1)
    print("check-env: compose.yaml, .env.example, the sites and the watched days of the statements agree")


if __name__ == "__main__":
    main()
