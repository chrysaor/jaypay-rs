#!/usr/bin/env python3
import pathlib
import re
import sys

PATH = pathlib.Path("infra", "docker", "service-images.yaml")
ENTRY = re.compile(r"^  ([a-z0-9-]+):\n    image: (\S+)\n    pull_policy: (missing|never)$", re.MULTILINE)


def load(root="."):
    text = (pathlib.Path(root) / PATH).read_text(encoding="utf-8")
    entries = {name: (image, policy) for name, image, policy in ENTRY.findall(text)}
    expected = "services:\n" + "".join(f"  {name}:\n    image: {image}\n    pull_policy: {policy}\n" for name, (image, policy) in entries.items())
    if text != expected:
        sys.exit(f"{PATH}: every entry must be `  <service>:` with `image:` and `pull_policy: missing` or `never`, and nothing else")
    for name, (image, policy) in entries.items():
        released = re.fullmatch(rf"ghcr\.io/chrysaor/jaypay-{name}:v\d+\.\d+\.\d+@sha256:[0-9a-f]{{64}}", image)
        if not (released if policy == "missing" else image == f"jaypay/{name}"):
            sys.exit(f"{PATH}: {name} must pull a released image by digest with pull_policy: missing, or run jaypay/{name} with pull_policy: never")
    return entries


def pulled(root="."):
    return sorted(name for name, (_, policy) in load(root).items() if policy == "missing")


def built(root="."):
    return sorted(name for name, (_, policy) in load(root).items() if policy == "never")


if __name__ == "__main__":
    commands = {"pulled": pulled, "built": built, "all": lambda root: sorted(load(root))}
    if sys.argv[1:] not in ([name] for name in commands):
        sys.exit(f"usage: service_images.py {'|'.join(commands)}")
    print(" ".join(commands[sys.argv[1]](pathlib.Path(__file__).resolve().parents[1])))
