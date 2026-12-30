from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from datetime import timedelta, timezone
from functools import partial
import json
from multiprocessing import get_context
from pathlib import Path
import subprocess
from uuid import UUID

import image_scan
from runtime_access import session
from runtime_health import Slot
from runtime_intake import revision
from runtime_intake_replay import literal
from runtime_inventory import require
from runtime_notice_recovery import Provider, postgres, query
from runtime_reports import policy_entries, policy_name, timestamp


def schema(admin, *names):
    for name in names:
        admin(Path(__file__).with_name("runtime_" + name + ".sql").read_text())


def evidence(snapshot, source, context):
    require(set(snapshot) == {"batch", "binding", "source", "history_complete", "inventory",
                               "covered", "metadata", "findings", "gaps"})
    require(snapshot["binding"] == context and snapshot["source"] == source and snapshot["batch"] == "lab")
    require(snapshot["history_complete"] is True and snapshot["inventory"] == snapshot["gaps"] == [])
    expected = set(context["expected"][source])
    require(expected and expected <= set(context["dependencies"]) and not expected.intersection(context["release"]))
    require(set(snapshot["covered"]) == set(snapshot["metadata"]) == expected)
    for item in snapshot["metadata"].values():
        require(set(item) == {"created", "scanner", "db", "evidence"})
        require(set(item["db"]) == {"Version", "UpdatedAt", "NextUpdate"})
        require(item["scanner"] == "0.76.2")
    rows = set()
    for target, advisory, package in snapshot["findings"]:
        require(target in expected and all(isinstance(v, str) and v and v == v.strip() for v in (advisory, package)))
        rows.add((target, advisory, package))
    return rows


def reserve(publisher, category):
    operation = "reserve_inventory('lab')" if category == "inventory" else f"reserve_mixed('{category}')"
    row = publisher(f"SELECT {operation}")
    return json.loads(row) if row else None


def resume(container, database, category):
    return reserve(partial(session, container, database, "publisher"), category)


def deliver(container, database, admin, categories):
    publisher = partial(session, container, database, "publisher")
    provider = Provider()
    with ThreadPoolExecutor(max_workers=2) as workers, ProcessPoolExecutor(
            max_workers=1, mp_context=get_context("spawn")) as restarted:
        for category, count in categories.items():
            path = "inventory" if category == "inventory" else "scan"
            dispatch = "dispatch_inventory" if category == "inventory" else "dispatch_mixed"
            for destination in ("repo", "alerts"):
                attempt = reserve(publisher, category)
                require(attempt["message"] == dict(count=count, link="https://private.invalid/" + path))
                require(attempt["destination"] == destination and reserve(publisher, category) == attempt)
                key = str(UUID(attempt["id"]))

                def send(_):
                    if publisher(f"SELECT {dispatch}('{key}')") == "t":
                        provider.send(1, key, destination)
                        return True
                    return False

                require(sum(workers.map(send, range(2))) == 1)
                require(not restarted.submit(resume, container, database, category).result(timeout=45))
                require(not provider.confirm(admin, 1, key, destination, "wrong"))
                receipt, = [row[3] for row in provider.effects if row[:3] == (1, key, destination)]
                require(provider.confirm(admin, 1, key, destination, receipt))
            require(not reserve(publisher, category))
    destinations = [entry[2] for entry in provider.effects]
    require(destinations == ["repo", "alerts"] * len(categories))
    return destinations.count("repo"), destinations.count("alerts")


def trial(container, database, slot, approved, observations, now):
    admin = partial(query, container, database, stderr=subprocess.PIPE)
    actor = partial(session, container, database)
    require(slot.register(admin) == "t")
    admin("INSERT INTO inventory_proofs(batch,scope,observations,approved,evaluated) "
          f"VALUES ('lab','primary',{literal(observations)},{literal(approved)},'{now.isoformat()}')")

    def submit(source, snapshot):
        records = observations if source == "runtime" else []
        return actor("adapter", f"SELECT submit_mixed('{source}',{literal(snapshot)},{literal(records)})")

    require(submit("daily", approved["daily"]) == "collecting")
    runtime = approved["runtime"]
    if database == "forged":
        require(submit("runtime", dict(runtime, findings=[])) == "held")
        require(submit("runtime", runtime) == "held")
        require(not reserve(partial(actor, "publisher"), "third-party"))
        require(not reserve(partial(actor, "publisher"), "inventory"))
        return
    state = "held" if runtime["gaps"] else "sealed"
    require(submit("runtime", runtime) == submit("runtime", runtime) == state)
    require(submit("daily", approved["daily"]) == state)
    read = "SELECT read_mixed()"
    for role in ("outsider", "publisher", "adapter"):
        try:
            actor(role, read)
        except subprocess.CalledProcessError as error:
            require("permission denied" in error.stderr)
        else:
            raise AssertionError("unexpected access")
    private = json.loads(actor("reviewer", read))
    findings = set(tuple(row) for snapshot in approved.values() for row in snapshot["findings"])
    unlisted = {item["target"] for item in observations}
    require(private["environments"] == slot.context["environments"])
    require(set(private["targets"]) == set(runtime["covered"]))
    require(set(map(tuple, private["findings"])) == findings and set(private["inventory"]) == unlisted)
    publisher = partial(actor, "publisher")
    if state == "held":
        require(not reserve(publisher, "third-party"))
        categories = {"health": 1}
    else:
        require(not reserve(publisher, "health"))
        categories = {"third-party": len(findings)}
    categories["inventory"] = len(unlisted)
    totals = deliver(container, database, admin, categories)
    admin("SELECT retire_scope('primary')")
    require(not actor("reviewer", read))
    return totals


def exercise(daily, runtime, observations, now, policy):
    context = daily["binding"]
    require(context["scope"] == "primary" and len(context["environments"]) == 1)
    require(context["date"] == now.date().isoformat())
    require(set(context) <= {"scope", "cluster", "namespace", "release_revision", "dependency_revision",
                             "repository", "environments", "approved", "release", "dependencies", "environment_links",
                             "catalog", "date", "policy", "references", "starts", "deadline", "expected"})
    require(all(context[k] for k in ("cluster", "namespace", "release_revision", "dependency_revision")))
    require(context["policy"] == revision(sorted(policy_entries(policy, now.date()), key=revision)))
    slot = Slot("lab", context, context["expected"], timestamp(context["starts"]), timestamp(context["deadline"]))
    require(slot.start <= now < slot.deadline and now.utcoffset() == timedelta(0))
    daily_rows = evidence(daily, "daily", context)
    runtime_rows = evidence(runtime, "runtime", context)
    require(daily_rows and daily_rows == runtime_rows and observations)
    for row in observations:
        require(set(row) == {"uid", "kind", "name", "containerID", "target", "proof"})
        require(row["target"] not in context["dependencies"] and row["target"] not in context["release"])
    require(len({revision(item["db"]) for source in (daily, runtime) for item in source["metadata"].values()}) == 1)
    with postgres(private=True) as container:
        admin = partial(query, container, "postgres", stderr=subprocess.PIPE)
        schema(admin, "notice", "intake", "health", "access", "inventory_delivery", "kind_mixed")
        for name in ("forged", "held", "complete"):
            admin(f"CREATE DATABASE {name} TEMPLATE postgres")
        approved = dict(daily=daily, runtime=runtime)
        trial(container, "forged", slot, approved, observations, now)
        issues, alerts = trial(container, "complete", slot, approved, observations, now)
        gap = dict(approved, runtime=dict(runtime, gaps=["unresolved"]))
        held_issues, held_alerts = trial(container, "held", slot, gap, observations, now)
    return dict(findings=len(daily_rows | runtime_rows), common=len(daily_rows & runtime_rows),
                uncovered=len({item["target"] for item in observations}), issues=issues, alerts=alerts,
                held_issues=held_issues, held_alerts=held_alerts)


def exercise_expiry(record, policy):
    day = timestamp(record["report"]["CreatedAt"]).astimezone(timezone.utc).date()
    image = record["name"] + "@" + record["digest"]
    name = policy_name(record["name"], False)
    require(not policy_entries(policy, day))
    blocked = image_scan.evaluate(image, record["report"], [], day, name)["blocked"]
    selected = blocked[0]
    item = dict(id=selected["id"], package=selected["package"])
    exception = dict(image=image_scan.repository(name), severity=selected["severity"], findings=[item],
                     issue="https://github.com/chrysaor/jaypay-rs/issues/1021",
                     reason="Isolated expiry replay", expires=day.isoformat())
    text = json.dumps(dict(exceptions=[exception]))
    with postgres(private=True) as container:
        admin = partial(query, container, "postgres", stderr=subprocess.PIPE)
        schema(admin, "notice")
        provider = Provider()
        for offset, batch in enumerate(("valid", "expired")):
            today = day + timedelta(days=offset)
            result = image_scan.evaluate(image, record["report"], policy_entries(text, today), today, name)
            hit = any(all(row[k] == value for k, value in item.items()) for row in result["blocked"])
            accepted = any(all(row[k] == value for k, value in item.items()) for row in result["accepted"])
            require(hit == bool(offset) and accepted != hit)
            categories = ["third-party"] if hit else []
            require(admin(f"SELECT plan(1,'{batch}',{literal(categories)},true)") == "t")
            claim = f"SELECT claim(1,'{batch}','third-party')"
            if hit:
                for destination in ("repo", "alerts"):
                    key = admin(claim)
                    require(key and admin(f"SELECT dispatch(1,'{key}')") == "t")
                    receipt = provider.send(1, key, destination)
                    require(provider.confirm(admin, 1, key, destination, receipt))
            require(not admin(claim))
        require([row[2] for row in provider.effects] == ["repo", "alerts"])
    return dict(expiry_suppressed=1, expiry_alerts=1)
