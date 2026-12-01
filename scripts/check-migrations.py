#!/usr/bin/env python3
import os
import re
import subprocess
import sys

MIGRATIONS = re.compile(r"^backend/services/([^/]+)/migrations/([^/]+)$")
RELEASE_TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
VERSIONED = re.compile(r"^(\d+)_\w+\.sql$")


def git(root, *args):
    result = subprocess.run(["git", "-C", root, *args], capture_output=True)
    if result.returncode != 0:
        sys.exit(f"git {' '.join(args)} failed:\n{result.stderr.decode(errors='replace')}")
    return result.stdout


def last_release(root):
    tags = [tag for tag in git(root, "tag", "--list", "v*").decode().split() if RELEASE_TAG.match(tag)]
    if tags:
        return max(tags, key=lambda tag: tuple(int(part) for part in RELEASE_TAG.match(tag).groups()))
    if git(root, "rev-parse", "--is-shallow-repository").decode().strip() == "true":
        sys.exit("no release tag vX.Y.Z found in a shallow clone: fetch the history and the tags, the check compares with the last release")
    return None


def released_migrations(root, tag):
    if tag is None:
        return []
    paths = git(root, "ls-tree", "-r", "--name-only", tag, "--", "backend/services").decode().splitlines()
    return [path for path in paths if MIGRATIONS.match(path)]


def current_migrations(root):
    services = os.path.join(root, "backend", "services")
    found = []
    for service in sorted(os.listdir(services)) if os.path.isdir(services) else []:
        folder = os.path.join(services, service, "migrations")
        if os.path.isdir(folder):
            found += [f"backend/services/{service}/migrations/{name}" for name in sorted(os.listdir(folder))]
    return found


def version(name):
    match = VERSIONED.match(name)
    return int(match.group(1)) if match else None


def check(root):
    tag = last_release(root)
    released = released_migrations(root, tag)
    current = current_migrations(root)
    errors = []
    highest = {}
    for path in released:
        service, name = MIGRATIONS.match(path).groups()
        if version(name) is not None:
            highest[service] = max(highest.get(service, 0), version(name))
        local = os.path.join(root, path)
        if not os.path.isfile(local):
            errors.append(f"{path} was released in {tag} and is gone: a released migration is never removed")
        elif git(root, "show", f"{tag}:{path}") != open(local, "rb").read():
            errors.append(f"{path} was released in {tag} and changed: correct it with a new migration")
    for path in current:
        if path in released:
            continue
        service, name = MIGRATIONS.match(path).groups()
        number = version(name)
        if number is None:
            errors.append(f"{path} is not named <version>_<description>.sql, so sqlx would not apply it as a forward migration")
        elif service in highest and number <= highest[service]:
            errors.append(f"{path} is numbered below or at {highest[service]}, which {service} released in {tag}: "
                          "a new migration takes a higher number")
    return tag, len(current), errors


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else "."
    tag, count, errors = check(root)
    for error in errors:
        print(error, file=sys.stderr)
    if errors:
        sys.exit(1)
    if tag is None:
        print(f"{count} migrations, no release yet, so none is released to compare with")
    else:
        print(f"{count} migrations, none of those released in {tag} changed, every new one numbered above them")


if __name__ == "__main__":
    main()
