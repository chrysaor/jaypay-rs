#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys

OWNERS = ("backend/services", "backend/libs")
MIGRATIONS = re.compile(rf"^((?:{'|'.join(map(re.escape, OWNERS))})/[^/]+)/migrations/([^/]+)$")
RELEASE_TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
VERSIONED = re.compile(r"^(\d+)_\w+\.sql$")
MOVED_TO_DURABLY = re.compile(r"^backend/libs/durably-(outbox|inbox|deadline|saga|events)/migrations/([^/]+)$")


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
    paths = git(root, "ls-tree", "-r", "--name-only", tag, "--", *OWNERS).decode().splitlines()
    return [path for path in paths if MIGRATIONS.match(path)]


def current_migrations(root):
    found = []
    for base in OWNERS:
        parent = os.path.join(root, base)
        for owner in sorted(os.listdir(parent)) if os.path.isdir(parent) else []:
            folder = os.path.join(parent, owner, "migrations")
            if os.path.isdir(folder):
                found += [f"{base}/{owner}/migrations/{name}" for name in sorted(os.listdir(folder))]
    return found


def durably_crate(root):
    manifest = os.path.join(root, "backend", "Cargo.toml")
    result = subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", manifest], capture_output=True)
    if result.returncode != 0:
        sys.exit(f"cargo metadata failed:\n{result.stderr.decode(errors='replace')}")
    for package in json.loads(result.stdout)["packages"]:
        if package["name"] == "durably" and package["source"]:
            return os.path.dirname(package["manifest_path"]), package["version"]
    sys.exit("the workspace does not depend on the crate durably, which holds the migrations that left backend/libs")


def moved_to_durably(root, tag, path, crate):
    part, name = MOVED_TO_DURABLY.match(path).groups()
    folder, crate_version = crate
    moved = os.path.join(folder, "migrations", part, name)
    if not os.path.isfile(moved):
        return f"{path} was released in {tag} and durably {crate_version} does not hold migrations/{part}/{name}"
    if git(root, "show", f"{tag}:{path}") != open(moved, "rb").read():
        return f"{path} was released in {tag} and migrations/{part}/{name} of durably {crate_version} holds another text"
    return None


def version(name):
    match = VERSIONED.match(name)
    return int(match.group(1)) if match else None


def check(root):
    tag = last_release(root)
    released = released_migrations(root, tag)
    current = current_migrations(root)
    errors = []
    highest = {}
    crate = None
    for path in released:
        owner, name = MIGRATIONS.match(path).groups()
        if version(name) is not None:
            highest[owner] = max(highest.get(owner, 0), version(name))
        local = os.path.join(root, path)
        if not os.path.isfile(local) and MOVED_TO_DURABLY.match(path):
            crate = crate or durably_crate(root)
            error = moved_to_durably(root, tag, path, crate)
            if error:
                errors.append(error)
        elif not os.path.isfile(local):
            errors.append(f"{path} was released in {tag} and is gone: a released migration is never removed")
        elif git(root, "show", f"{tag}:{path}") != open(local, "rb").read():
            errors.append(f"{path} was released in {tag} and changed: correct it with a new migration")
    for path in current:
        if path in released:
            continue
        owner, name = MIGRATIONS.match(path).groups()
        number = version(name)
        if number is None:
            errors.append(f"{path} is not named <version>_<description>.sql, so sqlx would not apply it as a forward migration")
        elif owner in highest and number <= highest[owner]:
            errors.append(f"{path} is numbered below or at {highest[owner]}, which {owner} released in {tag}: "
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
