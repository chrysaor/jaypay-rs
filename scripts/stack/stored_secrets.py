#!/usr/bin/env python3
import json
import sys

SHORTEST = 12


def secret_values(path):
    values = {}
    with open(path, encoding="utf-8") as handle:
        for line in handle.read().splitlines():
            if "=" not in line or line.lstrip().startswith("#"):
                continue
            key, value = line.split("=", 1)
            key = key.strip()
            if key.endswith("_USERNAME") or value == "":
                continue
            if len(value) < SHORTEST:
                sys.exit(f"stored-secrets: FAILED: the value of {key} has fewer than {SHORTEST} characters, too few to tell it from ordinary text")
            values[key] = value
    return values


def texts(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for key, inner in value.items():
            yield key
            yield from texts(inner)
    elif isinstance(value, list):
        for inner in value:
            yield from texts(inner)


def findings(values, rows):
    found = {}
    for line in rows:
        if not line.strip():
            continue
        row = json.loads(line)
        service = row.get("ServiceName") or "an unnamed service"
        held = list(texts(row))
        for key, value in values.items():
            if any(value in text for text in held):
                found[(key, service)] = found.get((key, service), 0) + 1
    return found


def report(table, found):
    return [f"{table}: {key} in {count} row(s) of {service}" for (key, service), count in sorted(found.items())]


def main(arguments):
    if len(arguments) != 2:
        sys.exit("usage: stored_secrets.py <env file> <table>, with the rows of the table as JSONEachRow on standard input")
    path, table = arguments
    lines = report(table, findings(secret_values(path), sys.stdin))
    if lines:
        print("\n".join(lines))
        sys.exit(1)


if __name__ == "__main__":
    main(sys.argv[1:])
