#!/usr/bin/env python3
import os
import re
import secrets
import string
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
EXAMPLE = os.path.join(ROOT, "infra", "docker", ".env.example")
COMPOSE_ENV = os.path.join(ROOT, "infra", "docker", ".env")
COMPOSE_FILE = os.path.join(ROOT, "infra", "docker", "compose.yaml")
PLACEHOLDER = re.compile(r"^([a-z-]*)<(hex|password):(\d+)>$")
PASSWORD_CLASSES = (string.ascii_uppercase, string.ascii_lowercase, string.digits, "!@%+-.:=^_~")


def password(length):
    alphabet = "".join(PASSWORD_CLASSES)
    while True:
        value = "".join(secrets.choice(alphabet) for _ in range(length))
        if all(any(character in group for character in value) for group in PASSWORD_CLASSES):
            return value


def generate(placeholder):
    prefix, kind, size = placeholder.group(1), placeholder.group(2), int(placeholder.group(3))
    return prefix + (secrets.token_hex(size) if kind == "hex" else password(size))


def read_env(path):
    entries = []
    if not os.path.exists(path):
        return entries
    with open(path, encoding="utf-8") as handle:
        for line in handle.read().splitlines():
            if "=" in line and not line.lstrip().startswith("#"):
                key, value = line.split("=", 1)
                entries.append((key.strip(), value))
    return entries


def is_set(value):
    return value != "" and not PLACEHOLDER.match(value) and not (value.startswith("<") and value.endswith(">"))


def compose_volumes():
    with open(COMPOSE_FILE, encoding="utf-8") as handle:
        project = re.search(r"^name: *(\S+)$", handle.read(), re.MULTILINE).group(1)
    listed = subprocess.run(["docker", "volume", "ls", "--quiet", "--filter", f"label=com.docker.compose.project={project}"],
                            stdout=subprocess.PIPE, text=True, check=True)
    return listed.stdout.split()


def init(target, project_volumes):
    if not os.path.exists(target):
        volumes = project_volumes()
        if volumes:
            sys.exit(f"init-env: FAILED: {os.path.relpath(target, ROOT)} is missing, but the volumes {', '.join(volumes)} "
                     "of the Compose project exist, and the databases in them keep the passwords of the .env they were created with. "
                     "A new .env would not match them, and every service with a database would restart with "
                     "password authentication failed. Copy infra/docker/.env from the checkout that created the volumes, "
                     "then run make up again.")
    write_env(target)


def write_env(target):
    current = dict(read_env(target))
    example = read_env(EXAMPLE)
    lines = []
    for key, example_value in example:
        value = current.get(key, "")
        if is_set(value):
            lines.append(f"{key}={value}")
            continue
        placeholder = PLACEHOLDER.match(example_value)
        if placeholder:
            value = generate(placeholder)
            print(f"init-env: generated {key}")
        else:
            value = example_value
            print(f"init-env: copied {key} from .env.example")
        lines.append(f"{key}={value}")
    known = {key for key, _ in example}
    lines.extend(f"{key}={value}" for key, value in current.items() if key not in known)

    descriptor = os.open(target + ".tmp", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")
    os.replace(target + ".tmp", target)
    os.chmod(target, 0o600)
    print(f"init-env: {os.path.relpath(target, ROOT)} is ready")


def main():
    if len(sys.argv) > 1:
        init(sys.argv[1], list)
    else:
        init(COMPOSE_ENV, compose_volumes)


if __name__ == "__main__":
    main()
