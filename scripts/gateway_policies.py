#!/usr/bin/env python3
import json
import sys


def refused(listing):
    lines = []
    for item in listing.get("items", []):
        for ancestor in item.get("status", {}).get("ancestors", []):
            for condition in ancestor.get("conditions", []):
                if condition.get("type") == "Accepted" and condition.get("status") != "True":
                    name = f"{item['kind']} {item['metadata']['namespace']}/{item['metadata']['name']}"
                    lines.append(f"{name}: {condition.get('message', condition.get('reason', ''))}")
    return sorted(set(lines))


if __name__ == "__main__":
    found = refused(json.load(sys.stdin))
    print("\n".join(found))
    sys.exit(1 if found else 0)
