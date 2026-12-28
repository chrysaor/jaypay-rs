import json
import sys
import time

import dev_observer
import rollout


COUNTS = {"writers", "in_flight", "unknown_bank", "consumers", "outbox", "financial_errors"}
CHECKS = {"write_fenced", "schema_compatible", "reconciled"}
TIMES = {"window_start", "window_end", "fenced_at", "checked_at"}


def returning(forward, plan):
    stage, started = forward["stage"], forward["stage_started_at"]
    return (
        isinstance(stage, str) and stage.strip() and stage.strip() != plan["stage"].strip()
        and rollout.count(started) and started < plan["stage_started_at"]
        and forward == dict(plan, stage=stage, stage_started_at=started,
                            baseline=plan["candidate"], candidate=plan["baseline"])
    )


def drained(drain, plan, report, now):
    identity = dict(run_id=plan["run_id"], stage=plan["stage"], source=plan["baseline"], target=plan["candidate"])
    return (
        set(drain) == identity.keys() | COUNTS | CHECKS | TIMES
        and all(drain[key] == value for key, value in identity.items())
        and all(drain[key] is True for key in CHECKS)
        and all(rollout.count(drain[key]) and drain[key] == 0 for key in COUNTS)
        and all(rollout.count(drain[key]) for key in TIMES)
        and drain["window_start"] == report["start"] and drain["window_end"] == report["end"]
        and report["end"] <= drain["fenced_at"] <= drain["checked_at"] <= now
    )


def judge(data, now):
    try:
        drain = data.get("drain")
        errors = drain.get("financial_errors") if isinstance(drain, dict) else None
        if rollout.count(errors) and errors:
            return "STOP"
        replay = data["replay"]
        report = replay["observed"]["report"]
        if rollout.financial_error(report):
            return "STOP"
        if set(data) != {"forward", "replay", "drain"} or not rollout.count(now):
            return "HOLD"
        decision = dev_observer.observe(replay, now)
        if decision == "HOLD" or not returning(data["forward"], replay["expected"]):
            return "HOLD"
        if decision == "STOP":
            return "STOP"
        return "PASS" if drained(drain, replay["expected"], report, now) else "HOLD"
    except (KeyError, TypeError, ValueError, AttributeError, RecursionError):
        return "HOLD"


def main():
    try:
        raw = sys.stdin.buffer.read(dev_observer.LIMIT + 1)
        if len(raw) > dev_observer.LIMIT:
            raise ValueError
        decision = judge(json.loads(raw.decode(), object_pairs_hook=rollout.unique_fields), int(time.time()))
    except (ValueError, RecursionError):
        decision = "HOLD"
    print(f"Dev rollback rehearsal only: {decision}")
    return {"PASS": 0, "HOLD": 2, "STOP": 1}[decision]


if __name__ == "__main__":
    sys.exit(main())
