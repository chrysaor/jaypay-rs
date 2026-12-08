#!/usr/bin/env python3
import argparse
import json
import sys


def values(path, without):
    found = {}
    with open(path, encoding="utf-8") as handle:
        for line in handle.read().splitlines():
            if "=" not in line or line.lstrip().startswith("#"):
                continue
            key, value = line.split("=", 1)
            key = key.strip()
            if value and key not in without:
                found[key] = value
    return found


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("file")
    parser.add_argument("--without", action="append", default=[])
    arguments = parser.parse_args()
    try:
        found = values(arguments.file, set(arguments.without))
    except OSError as error:
        sys.exit(f"secret-document: FAILED: {arguments.file}: {error.strerror}")
    if not found:
        sys.exit(f"secret-document: FAILED: {arguments.file} holds no key with a value")
    json.dump(found, sys.stdout)


if __name__ == "__main__":
    main()
