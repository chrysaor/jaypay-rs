#!/usr/bin/env python3
from collections import Counter
import json
import os
import re
import sys

RULES = os.path.join("infra", "docker", "prometheus", "alerts.yml")
DOCUMENT = os.path.join("docs", "alerts.md")
INVENTORY = os.path.join("docs", "alert-areas.json")
AREAS = {
    "Payouts and settlement", "Payments and refunds", "Ledger and holds", "Bank and statements",
    "Top-ups", "Remittances", "Accounts and approvals", "Events and deadlines",
    "Database and workers", "Service and monitoring health",
}
SEVERITIES = ("critical", "warning")
ALERT = re.compile(r"^      - alert: (\S+)\n(.*?)(?=^      - |^  - name: |\Z)", re.MULTILINE | re.DOTALL)
LABELS = re.compile(r"^        labels:\n((?:          .*\n)+)", re.MULTILINE)
LISTED = re.compile(r"^\| `(\w+)` \| (\w+) \|", re.MULTILINE)


def alerts(text):
    found = {}
    for name, body in ALERT.findall(text):
        labels = LABELS.search(body)
        pairs = dict(line.strip().split(": ", 1) for line in labels.group(1).splitlines()) if labels else {}
        expression = re.search(r"^        expr: (.*(?:\n          .*)*)", body, re.MULTILINE)
        found[name] = {"labels": pairs, "expr": expression.group(1) if expression else ""}
    return found


def keeps_service(expression):
    grouped = re.search(r"\bby \(([^)]*)\)", expression)
    return grouped is None or "service" in [label.strip() for label in grouped.group(1).split(",")]


def listed(text):
    return dict(LISTED.findall(text.split("## The alerts", 1)[-1]))


def unique_areas(pairs):
    areas = {}
    for area, names in pairs:
        if area in areas:
            raise ValueError(f"{area} appears twice")
        areas[area] = names
    return areas


def area_problems(known, areas):
    if not isinstance(areas, dict):
        return [f"{INVENTORY}: expected a map of areas"]
    found = [f"{INVENTORY}: missing area {area}" for area in sorted(AREAS - areas.keys())]
    assigned = Counter()
    for area, names in areas.items():
        if area not in AREAS:
            found.append(f"{INVENTORY}: unknown area {area}")
        if not isinstance(names, list) or not names or not all(isinstance(name, str) for name in names):
            found.append(f"{INVENTORY}: {area} needs a nonempty list of alert names")
            continue
        assigned.update(names)
    for name in sorted(set(known) | assigned.keys()):
        if name not in known:
            found.append(f"{INVENTORY}: unknown alert {name}")
        elif assigned[name] != 1:
            found.append(f"{INVENTORY}: {name} appears {assigned[name]} times, expected once")
    return found


def render_problems(rules, groups):
    parsed = Counter(rule["alert"] for group in groups for rule in group["rules"] if "alert" in rule)
    source = Counter(name for name, _ in ALERT.findall(rules))
    return [f"{RULES}: {name} appears {source[name]} times in the inventory input and {parsed[name]} times in Dev"
            for name in sorted(source.keys() | parsed.keys()) if source[name] != parsed[name]]


def problems(rules, document):
    found = []
    stated = listed(document)
    known = alerts(rules)
    definitions = ALERT.findall(rules)
    for name, count in Counter(name for name, _ in definitions).items():
        if count > 1:
            found.append(f"{RULES}: {name} is defined {count} times")
    for name, alert in known.items():
        severity = alert["labels"].get("severity")
        if severity not in SEVERITIES:
            found.append(f"{RULES}: {name} has the severity {severity or 'none'}, not critical or warning")
        if "service" not in alert["labels"] and not keeps_service(alert["expr"]):
            found.append(f"{RULES}: {name} groups its expression without service and names no service in its labels")
        if name not in stated:
            found.append(f"{DOCUMENT}: {name} is not listed")
        elif severity in SEVERITIES and stated[name] != severity:
            found.append(f"{DOCUMENT}: {name} is listed as {stated[name]}, the rule says {severity}")
    found += [f"{DOCUMENT}: {name} is listed, and {RULES} has no such alert" for name in stated if name not in known]
    if not known:
        found.append(f"{RULES}: no alert was read")
    return found


def main():
    root = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else ".")
    with open(os.path.join(root, RULES), encoding="utf-8") as rules, open(os.path.join(root, DOCUMENT), encoding="utf-8") as document:
        text = rules.read()
        found = problems(text, document.read())
    known = alerts(text)
    try:
        with open(os.path.join(root, INVENTORY), encoding="utf-8") as source:
            areas = json.load(source, object_pairs_hook=unique_areas)
        found.extend(area_problems(known, areas))
    except (OSError, ValueError) as error:
        found.append(f"{INVENTORY}: {error}")
    for problem in found:
        print(f"alert-rules: FAILED: {problem}")
    if found:
        sys.exit(1)
    print(f"alert-rules: {len(known)} alerts in {len(AREAS)} areas, each with a severity and a service, and {DOCUMENT} lists each with that severity")


if __name__ == "__main__":
    main()
