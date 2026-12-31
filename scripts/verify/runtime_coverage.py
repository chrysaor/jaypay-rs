import re

from runtime_intake import revision
from runtime_inventory import require
from runtime_shared import CHILD, CONFIG, PLATFORM, REPO
from runtime_watch import token


TARGET = [REPO, CHILD, CONFIG, PLATFORM, "v8"]


def instance(row):
    require(isinstance(row, list) and len(row) == 10)
    uid, kind, name, identity, restart = row[:5]
    require(kind == "regular" and all(token(item) for item in (uid, name, identity)))
    require(type(restart) is int and restart >= 0)
    identity = identity.removeprefix("containerd://")
    require(re.fullmatch("[0-9a-f]{64}", identity))
    return (uid, name), identity, restart


def verify_trace(scope, initial, reference, observed, ledger, marker, plan):
    require(isinstance(plan, dict) and plan.get("scope") == revision(scope))
    require([plan.get(key) for key in ("repo", "child", "config", "platform", "variant")] == TARGET)
    verify_instances(scope, initial, reference, observed, ledger, marker)
    require(all(row[5:] == TARGET for row in ledger))


def verify_instances(scope, initial, reference, observed, ledger, marker):
    require(isinstance(scope, dict) and set(scope) == {"cluster", "namespace", "observer", "run"})
    require(token(initial) and all(token(value) for value in scope.values()))
    require(isinstance(observed, list) and observed and observed == reference)
    require(isinstance(ledger, list) and ledger)
    expected = {}
    for row in ledger:
        _, identity, _ = instance(row)
        require(identity not in expected)
        expected[identity] = row

    listed, seen, live, versions = [], set(), set(), set()
    current, accounted = {}, set()
    for index, event in enumerate(observed):
        require(isinstance(event, dict) and set(event) == {"kind", "uid", "version", "nonce", "instances"})
        kind, uid, version = event["kind"], event["uid"], event["version"]
        require(token(uid) and token(version) and (uid, version) not in versions)
        versions.add((uid, version))
        if kind == "LIST":
            require(index == len(listed) and (not listed or uid > listed[-1]))
            listed.append(uid)
        if kind in ("LIST", "ADDED"):
            require(uid not in seen)
            seen.add(uid)
            live.add(uid)
        else:
            require(kind in ("MODIFIED", "DELETED") and uid in live)
            if kind == "DELETED":
                live.remove(uid)
        if index == len(observed) - 1:
            require(kind == "MODIFIED" and uid in listed and event["nonce"] == scope["run"])
            require(marker == [uid, version, scope["run"]])
        else:
            require(event["nonce"] == "")

        require(isinstance(event["instances"], list))
        names = set()
        for row in event["instances"]:
            key, identity, restart = instance(row)
            require(key[0] == uid and key not in names and expected.get(identity) == row)
            names.add(key)
            previous = current.get(key)
            if previous != identity:
                require(restart == (expected[previous][4] + 1 if previous else 0))
                current[key] = identity
                accounted.add(identity)
    require(accounted == expected.keys() and seen == {uid for uid, _ in current})
    require(revision(reference) == revision(observed))
