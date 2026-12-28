import json
import sys
import time

import rollout
from dev_membership import membership


INTERVAL = 10
REQUESTS = "rollout_http_server_requests_seconds_count"
PAYMENT_ROUTES = {"/payment/request", "/payment/checkout/{sessionId}/approve"}
HTTP_STATUSES = {str(code) for code in range(100, 600)}
LIMIT = 4 * 1024 * 1024


def samples(response, name, start, end):
    if set(response) != {"status", "data"} or response["status"] != "success":
        raise ValueError
    matrix = response["data"]
    if matrix["resultType"] != "matrix" or not isinstance(matrix["result"], list):
        raise ValueError
    seen = set()
    times = {}
    active = set()
    for series in matrix["result"]:
        metric = series["metric"]
        instance = metric["instance"]
        labels = {"__name__": name, "job": "jaypay-rollout", "namespace": "dev",
                  "service": "payment-service", "instance": instance}
        if not all(isinstance(label, str) for label in metric.values()) or not labels.items() <= metric.items():
            raise ValueError
        if name == "up" and (instance in times or metric != labels):
            raise ValueError
        if name == REQUESTS:
            if set(metric) != set(labels) | {"method", "uri", "status", "outcome"}:
                raise ValueError
            if metric["status"] not in HTTP_STATUSES:
                raise ValueError
        identity = frozenset(metric.items())
        if identity in seen or not isinstance(series["values"], list) or not series["values"]:
            raise ValueError
        seen.add(identity)
        stamps = set()
        previous = -1
        counter = 0
        for pair in series["values"]:
            if not isinstance(pair, list) or len(pair) != 2:
                raise ValueError
            stamp, value = pair
            if type(stamp) not in (int, float) or not start <= stamp < end or stamp <= previous:
                raise ValueError
            if not isinstance(value, str) or not value.isascii() or not value.isdecimal():
                raise ValueError
            amount = int(value)
            if (name == "up" and amount != 1) or amount < counter:
                raise ValueError
            previous, counter = stamp, amount
            stamps.add(stamp)
        if times.setdefault(instance, stamps) != stamps:
            raise ValueError
        if (name == REQUESTS and metric["method"] == "POST" and metric["uri"] in PAYMENT_ROUTES
                and counter > int(series["values"][0][1])):
            active.add(instance)
    return times, active


def observed_inventory(data, members, start, end):
    up, _ = samples(data["up"], "up", start, end)
    requests, active = samples(data["requests"], REQUESTS, start, end)
    if up.keys() != members.keys() or up != requests:
        raise ValueError
    if {members[address][1]["cohort"] for address in active} != {"baseline", "candidate"}:
        raise ValueError
    inventory = {}
    for address, stamps in up.items():
        ordered = sorted(stamps)
        if ordered[0] - start >= INTERVAL or end - ordered[-1] > INTERVAL:
            raise ValueError
        if any(b - a > INTERVAL for a, b in zip(ordered, ordered[1:])):
            raise ValueError
        uid, row = members[address]
        inventory[uid] = row
    return inventory


def observe(data, now):
    try:
        observed = data["observed"]
        report = observed["report"]
        if rollout.financial_error(report):
            return "STOP"
        if set(data) != {"context", "expected", "observed", "artifacts", "pods", "slices", "up", "requests"}:
            return "HOLD"
        expected = data["expected"]
        if data["context"] != "dev" or rollout.judge_stage(expected, observed, now) == "HOLD":
            return "HOLD"
        members = membership(data, now)
        planned = dict(members.values())
        covered = observed_inventory(data, members, report["start"], report["end"])
        return rollout.judge_stage(expected | {"pods": planned}, observed | {"pods": covered}, now, pods=True)
    except (KeyError, TypeError, ValueError, IndexError, AttributeError, OverflowError, RecursionError):
        return "HOLD"


def main():
    try:
        raw = sys.stdin.buffer.read(LIMIT + 1)
        if len(raw) > LIMIT:
            raise ValueError
        decision = observe(json.loads(raw.decode(), object_pairs_hook=rollout.unique_fields), int(time.time()))
    except (ValueError, RecursionError):
        decision = "HOLD"
    print(f"Dev replay only: {decision}")
    return {"PASS": 0, "HOLD": 2, "STOP": 1}[decision]


if __name__ == "__main__":
    sys.exit(main())
