#!/usr/bin/env python3
import pathlib
import re
import sys

PATH = pathlib.Path("infra", "docker", "service-images.yaml")
ENTRY = re.compile(r"^  ([a-z0-9-]+):\n    image: (\S+)\n    pull_policy: never$", re.MULTILINE)


def load(root="."):
    text = (pathlib.Path(root) / PATH).read_text(encoding="utf-8")
    entries = dict(ENTRY.findall(text))
    expected = "services:\n" + "".join(f"  {name}:\n    image: {image}\n    pull_policy: never\n" for name, image in entries.items())
    if text != expected:
        sys.exit(f"{PATH}: every entry must be `  <service>:` with `image:` and `pull_policy: never`, and nothing else")
    for name, image in entries.items():
        if image != f"jaypay/{name}":
            sys.exit(f"{PATH}: {name} must run jaypay/{name}, the image this repository builds")
    return entries


def built(root="."):
    return sorted(load(root))


if __name__ == "__main__":
    if sys.argv[1:] != ["built"]:
        sys.exit("usage: service_images.py built")
    print(" ".join(built(pathlib.Path(__file__).resolve().parents[2])))
