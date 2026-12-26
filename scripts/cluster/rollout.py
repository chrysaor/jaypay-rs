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


def financial_error(report):
    if not isinstance(report, dict):
        return False
    for key in ("baseline", "candidate"):
        side = report.get(key)
        if isinstance(side, dict) and count(side.get("financial_errors")) and side["financial_errors"]:
            return True
    return False


def judge(report, now):
    if not isinstance(report, dict):
        return "HOLD"
    if financial_error(report):
        return "STOP"
    sides = [report.get(key) for key in ("baseline", "candidate")]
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


def covers_stage(inventory, plan, start, end):
    if not isinstance(inventory, dict):
        return False
    intervals = {"baseline": [], "candidate": []}
    for uid, pod in inventory.items():
        if not isinstance(uid, str) or not re.fullmatch("[a-zA-Z0-9-]+", uid):
            return False
        if not isinstance(pod, dict) or set(pod) != {"cohort", "revision", "digest", "start", "end"}:
            return False
        cohort = pod["cohort"]
        if not isinstance(cohort, str) or cohort not in intervals:
            return False
        if any(pod[field] != plan[cohort][field] for field in ("revision", "digest")):
            return False
        first, last = pod["start"], pod["end"]
        if not count(first) or not count(last) or not start <= first < last <= end:
            return False
        intervals[cohort].append((first, last))
    for spans in intervals.values():
        through = start
        for first, last in sorted(spans):
            if first > through:
                return False
            through = max(through, last)
        if through != end:
            return False
    return True


def judge_stage(expected, observed, now, pods=False):
    if not isinstance(observed, dict):
        return "HOLD"
    report = observed.get("report")
    if financial_error(report):
        return "STOP"
    extra = {"pods"} if pods else set()
    if not isinstance(report, dict) or set(observed) != {"run_id", "stage", "report"} | extra:
        return "HOLD"
    if not isinstance(expected, dict) or set(expected) != {
        "environment", "policy", "run_id", "stage", "stage_started_at", "baseline", "candidate"
    } | extra:
        return "HOLD"
    if expected["environment"] != "dev" or expected["policy"] != "dev-v1":
        return "HOLD"
    for key in ("run_id", "stage"):
        value = expected[key]
        if not isinstance(value, str) or not value.strip() or value != observed[key]:
            return "HOLD"
    started = expected["stage_started_at"]
    if not count(started) or not count(report.get("start")) or report["start"] < started:
        return "HOLD"
    for key in ("baseline", "candidate"):
        side = report.get(key)
        if not isinstance(side, dict) or expected[key] != {field: side.get(field) for field in ("revision", "digest")}:
            return "HOLD"
    decision = judge(report, now)
    if pods and decision != "HOLD":
        if expected["pods"] != observed["pods"]:
            return "HOLD"
        for envelope in (expected, observed):
            if not covers_stage(envelope["pods"], expected, report["start"], report["end"]):
                return "HOLD"
    return decision


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError
    return result


def main(stage=False, pods=False):
    try:
        report = json.load(sys.stdin, object_pairs_hook=unique_fields)
        now = int(time.time())
        if (stage or pods) and isinstance(report, dict):
            expected = report.get("expected") if set(report) == {"expected", "observed"} else None
            decision = judge_stage(expected, report.get("observed"), now, pods=pods)
        elif stage or pods:
            decision = "HOLD"
        else:
            decision = judge(report, now)
    except (ValueError, RecursionError):
        decision = "HOLD"
    print(f"Dev rehearsal only: {decision}")
    return {"PASS": 0, "HOLD": 2, "STOP": 1}[decision]


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--stage"], ["--stage-pods"]):
        sys.exit(2)
    sys.exit(main(stage=sys.argv[1:] == ["--stage"], pods=sys.argv[1:] == ["--stage-pods"]))
