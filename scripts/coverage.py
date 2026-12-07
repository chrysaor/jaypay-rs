#!/usr/bin/env python3
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FRONTEND_APPS = ("web", "admin", "settlement")


def frontend_row(app):
    summary = json.loads((ROOT / f"frontend/apps/{app}/coverage/coverage-summary.json").read_text())
    lines = summary["total"]["lines"]
    return (f"frontend {app}", lines["covered"], lines["total"])


def frontend_rows():
    return [frontend_row(app) for app in FRONTEND_APPS]


AREAS = {"frontend": frontend_rows}


def percent(covered, total):
    return f"{100 * covered / total:.1f}%" if total else "n/a"


def main(areas):
    unknown = [a for a in areas if a not in AREAS]
    if unknown:
        sys.exit(f"unknown area: {' '.join(unknown)} (known: {' '.join(AREAS)})")
    rows = []
    for area in areas:
        try:
            rows += AREAS[area]()
        except FileNotFoundError as missing:
            sys.exit(f"coverage: no {area} report at {missing.filename}, run make coverage")
    print("### Line coverage\n")
    print("| Area | Lines covered | Line coverage |")
    print("| --- | ---: | ---: |")
    for name, covered, total in rows:
        print(f"| {name} | {covered} / {total} | {percent(covered, total)} |")


if __name__ == "__main__":
    main(sys.argv[1:] or list(AREAS))
