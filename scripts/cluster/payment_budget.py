import datetime
import json
import os
import sys

from rollout import unique_fields


POLICY = "payment-28d-v1"
OBSERVED_POLICY = "payment-28d-v2"
ENVIRONMENTS = ("local", "dev", "prod")
SOURCES = ("synthetic", "observed")
COUNTS = {"eligible", "decided", "within_2s", "financial_errors"}
DAY_FIELDS = COUNTS | {"date", "complete", "reconciled"}
MEASURED_FIELDS = DAY_FIELDS | {"source", "environment", "expected", "covered"}
MAX_BYTES = 65536


def objective(eligible, good, divisor):
    bad = eligible - good
    allowed = eligible // divisor
    return {
        "good": good,
        "bad": bad,
        "allowed": allowed,
        "remaining": allowed - bad,
        "met": bad <= allowed,
    }


def hold(reason):
    return {"status": "HOLD", "reason": reason}


def full_day(windows):
    if not isinstance(windows, dict) or not windows:
        return False
    for pod, window in windows.items():
        if not isinstance(pod, str) or not pod.strip() or pod.strip() != pod:
            return False
        if not isinstance(window, list) or len(window) != 2:
            return False
        start, end = window
        if type(start) is not int or type(end) is not int or not 0 <= start < end <= 86400:
            return False
    through = 0
    for start, end in sorted(windows.values()):
        if start > through:
            return False
        through = max(through, end)
    return through == 86400


def evaluate(report, today, environment=None):
    result = assess(report, today, environment)
    if isinstance(report, dict) and report.get("source") in SOURCES:
        days = report.get("days")
        if isinstance(days, list) and any(isinstance(day, dict) and "source" in day and day["source"] != report["source"] for day in days):
            return result
        result["source"] = report["source"]
    return result


def assess(report, today, environment):
    days = report.get("days") if isinstance(report, dict) else None
    if not isinstance(days, list):
        return hold("invalid_report")
    for day in days:
        errors = day.get("financial_errors") if isinstance(day, dict) else None
        if type(errors) is int and errors > 0:
            return {"status": "STOP", "reason": "financial_errors"}
    if set(report) != {"policy", "source", "days"}:
        return hold("invalid_policy_or_fields")
    if report["source"] not in SOURCES:
        return hold("invalid_source")
    observed = report["source"] == "observed"
    if report["policy"] != (OBSERVED_POLICY if observed else POLICY):
        return hold("invalid_policy_or_fields")
    if observed and environment not in ENVIRONMENTS:
        return hold("unknown_environment")
    if not observed and environment is not None:
        return hold("synthetic_evidence")
    fields = MEASURED_FIELDS if observed else DAY_FIELDS
    expected = {(today - datetime.timedelta(days=n)).isoformat() for n in range(1, 29)}
    if len(days) != 28:
        return hold("incomplete_window")
    for day in days:
        if not isinstance(day, dict) or set(day) != fields:
            return hold("invalid_day")
        if not isinstance(day["date"], str) or day["date"] not in expected:
            return hold("unexpected_or_duplicate_date")
        expected.remove(day["date"])
        if observed:
            if day["environment"] != environment or day["source"] != "observed":
                return hold("mixed_evidence")
            if not full_day(day["expected"]) or not full_day(day["covered"]) or day["expected"] != day["covered"]:
                return hold("incomplete_replica_coverage")
        if day["complete"] is not True or day["reconciled"] is not True:
            return hold("incomplete_or_unreconciled")
        if any(type(day[key]) is not int or not 0 <= day[key] < 2**63 for key in COUNTS):
            return hold("invalid_count")
        if not day["within_2s"] <= day["decided"] <= day["eligible"]:
            return hold("inconsistent_counts")
    eligible = sum(day["eligible"] for day in days)
    if not eligible:
        return hold("no_eligible_payments")
    decision = objective(eligible, sum(day["decided"] for day in days), 1000)
    latency = objective(eligible, sum(day["within_2s"] for day in days), 100)
    exhausted = min(decision["remaining"], latency["remaining"]) <= 0
    return {
        "status": "EXHAUSTED" if exhausted else "AVAILABLE",
        "policy": report["policy"],
        **({"environment": environment} if observed else {}),
        "start": (today - datetime.timedelta(days=28)).isoformat(),
        "end_exclusive": today.isoformat(),
        "eligible": eligible,
        "decision": decision,
        "latency": latency,
    }


def main():
    try:
        raw = sys.stdin.buffer.read(MAX_BYTES + 1)
        if len(raw) > MAX_BYTES:
            result = hold("input_too_large")
        else:
            report = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
            result = evaluate(report, datetime.datetime.now(datetime.timezone.utc).date(), os.getenv("PAYMENT_BUDGET_ENVIRONMENT"))
    except (ValueError, RecursionError):
        result = hold("invalid_json")
    print(json.dumps({"mode": "shadow", **result}, sort_keys=True))
    return 0 if result["status"] == "AVAILABLE" else 1


if __name__ == "__main__":
    sys.exit(main())
