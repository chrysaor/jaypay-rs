import json
import re
import sys
import time


COUNTS = {"requests", "errors", "payments", "decisions", "timely", "financial_errors"}


def count(value):
    return type(value) is int and value >= 0


def complete(side):
    if not isinstance(side, dict) or set(side) != COUNTS | {"revision", "digest"}:
        return False
    if not all(count(side[key]) for key in COUNTS):
        return False
    return (
        isinstance(side["revision"], str) and re.fullmatch("[a-z0-9]{1,10}", side["revision"])
        and isinstance(side["digest"], str) and re.fullmatch("sha256:[0-9a-f]{64}", side["digest"])
        and side["requests"] >= 200 and side["errors"] <= side["requests"]
        and 100 <= side["payments"] <= side["requests"] and side["timely"] <= side["decisions"] <= side["payments"]
    )


def judge(report, now):
    if not isinstance(report, dict):
        return "HOLD"
    sides = [report.get(key) for key in ("baseline", "candidate")]
    for side in sides:
        if isinstance(side, dict) and count(side.get("financial_errors")) and side["financial_errors"]:
            return "STOP"
    if set(report) != {"environment", "policy", "start", "end", "reconciled", "baseline", "candidate"}:
        return "HOLD"
    if report["environment"] != "dev" or report["policy"] != "dev-v1" or report["reconciled"] is not True:
        return "HOLD"
    start, end = report["start"], report["end"]
    if not count(start) or not count(end) or end - start < 180 or not 0 <= now - end <= 60:
        return "HOLD"
    if not all(complete(side) for side in sides):
        return "HOLD"
    if any(sides[0][key] == sides[1][key] for key in ("revision", "digest")):
        return "HOLD"
    for side in sides:
        if (100 * side["errors"] > side["requests"]
                or 100 * side["decisions"] < 99 * side["payments"]
                or 100 * side["timely"] < 95 * side["payments"]):
            return "STOP"
    return "PASS"


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError
    return result


def main():
    try:
        report = json.load(sys.stdin, object_pairs_hook=unique_fields)
        decision = judge(report, int(time.time()))
    except (ValueError, RecursionError):
        decision = "HOLD"
    print(f"Dev rehearsal only: {decision}")
    return {"PASS": 0, "HOLD": 2, "STOP": 1}[decision]


if __name__ == "__main__":
    sys.exit(main())
