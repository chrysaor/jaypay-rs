#!/usr/bin/env python3
import os
import re
import sys

RULES = os.path.join("infra", "docker", "prometheus", "alerts.yml")
DOCUMENT = os.path.join("docs", "alerts.md")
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


def problems(rules, document):
    found = []
    stated = listed(document)
    known = alerts(rules)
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
        found = problems(rules.read(), document.read())
        rules.seek(0)
        count = len(alerts(rules.read()))
    for problem in found:
        print(f"alert-rules: FAILED: {problem}")
    if found:
        sys.exit(1)
    print(f"alert-rules: {count} alerts, each with a severity and a service, and {DOCUMENT} lists each with that severity")


if __name__ == "__main__":
    main()
