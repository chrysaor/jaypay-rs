#!/usr/bin/env python3
import os
import re
import subprocess
import sys

OWNERS = ("backend/services", "backend/libs")
MIGRATIONS = re.compile(rf"^((?:{'|'.join(map(re.escape, OWNERS))})/[^/]+)/migrations/([^/]+)$")
RELEASE_TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
VERSIONED = re.compile(r"^(\d+)_\w+\.sql$")
RELEASE_LINE = re.compile(r"^(?:release|backport)/(\d+)\.(\d+)\.(\d+)(?:-|$)")


def git(root, *args):
    result = subprocess.run(["git", "-C", root, *args], capture_output=True)
    if result.returncode != 0:
        sys.exit(f"git {' '.join(args)} failed:\n{result.stderr.decode(errors='replace')}")
    return result.stdout


def numbers(match):
    return tuple(int(part) for part in match.groups())


def branches(root):
    head = os.environ.get("MIGRATIONS_HEAD") or git(root, "branch", "--show-current").decode().strip()
    return head, os.environ.get("MIGRATIONS_BASE", "")


def release_line(head, base):
    match = RELEASE_LINE.match(base) or RELEASE_LINE.match(head)
    return numbers(match) if match else None


def last_release(root, line):
    tags = [tag for tag in git(root, "tag", "--list", "v*").decode().split() if RELEASE_TAG.match(tag)]
    if line:
        tags = [tag for tag in tags if numbers(RELEASE_TAG.match(tag)) < line]
    if tags:
        return max(tags, key=lambda tag: numbers(RELEASE_TAG.match(tag)))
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


def version(name):
    match = VERSIONED.match(name)
    return int(match.group(1)) if match else None


def backported_migrations(root, head, base, line):
    if not (head.startswith("backport/") or base.startswith("release/")):
        return []
    release = f"release/{'.'.join(map(str, line))}"
    changed = git(root, "diff", "--name-only", "--merge-base", f"origin/{release}", "--", *OWNERS).decode().splitlines()
    return [f"{path} is a migration in a backport to {release}: correct it without one, or in the next release"
            for path in changed if MIGRATIONS.match(path)]


def check(root):
    head, base = branches(root)
    line = release_line(head, base)
    tag = last_release(root, line)
    released = released_migrations(root, tag)
    current = current_migrations(root)
    errors = backported_migrations(root, head, base, line) if line else []
    highest = {}
    for path in released:
        owner, name = MIGRATIONS.match(path).groups()
        if version(name) is not None:
            highest[owner] = max(highest.get(owner, 0), version(name))
        local = os.path.join(root, path)
        if not os.path.isfile(local):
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
