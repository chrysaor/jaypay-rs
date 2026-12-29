#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys

INTERPOLATION = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*)")
DEFAULTED = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*):?-")
SAME_IN_BOTH = (
    (("money-service", "CASH_STATEMENT_WATCHED_DAYS"), ("banking-service", "BANKING_STATEMENT_RECHECK_DAYS"), "5"),
    (("money-service", "BUSINESS_TIME_ZONE"), ("banking-service", "BUSINESS_TIME_ZONE"), "Asia/Tokyo"),
    (("money-service", "BUSINESS_TIME_ZONE"), ("payment-service", "BUSINESS_TIME_ZONE"), "Asia/Tokyo"),
)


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


def set_in_values(root, environment, service, key, unless_set):
    path = os.path.join(root, "deploy", "envs", environment, "service", f"{service}.yaml")
    found = re.findall(rf"^\s+{key}:\s*[\"']?([^\"'\s#]+)", read(path), re.MULTILINE)
    return found[-1] if found else unless_set


def settings_of_both_services(root, services):
    problems = []
    places = {"compose.yaml": lambda service, key, unless_set: str((services[service].get("environment") or {}).get(key, unless_set))}
    for environment in sorted(os.listdir(os.path.join(root, "deploy", "envs"))):
        if os.path.isdir(os.path.join(root, "deploy", "envs", environment, "service")):
            places[f"deploy/envs/{environment}"] = lambda service, key, unless_set, environment=environment: set_in_values(root, environment, service, key, unless_set)
    for place, value_of in places.items():
        for (one, of_one), (other, of_other), unless_set in SAME_IN_BOTH:
            in_one, in_other = value_of(one, of_one, unless_set), value_of(other, of_other, unless_set)
            if in_one != in_other:
                problems.append(f"{place}: {of_one} of {one} is {in_one} but {of_other} of {other} is {in_other}")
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
    problems += settings_of_both_services(root, services)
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
    print("check-env: compose.yaml, .env.example, the sites, the watched days of the statements and the business time zone agree")


if __name__ == "__main__":
    main()
