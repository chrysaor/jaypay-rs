from copy import deepcopy
from functools import partial
import json
from concurrent.futures import ProcessPoolExecutor
from multiprocessing import get_context
from pathlib import Path
from time import monotonic

from runtime_intake import binding, daily_snapshot, runtime_snapshot, target_key
from runtime_intake_cases import exercise
from runtime_inventory import require
from runtime_notice_recovery import Provider, postgres, query
from test_image_scan import finding
from test_runtime_identity import sample
from test_runtime_reports import NOW


def literal(value):
    return "'" + json.dumps(value, sort_keys=True).replace("'", "''") + "'"


def restart(container, attempt):
    with ProcessPoolExecutor(max_workers=1, mp_context=get_context("spawn")) as pool:
        return pool.submit(resume, container, attempt).result(timeout=45)


def resume(container, attempt):
    from uuid import UUID

    db = partial(query, container, "postgres")
    require(not db("SELECT claim(1,'pilot','release')"))
    return db(f"SELECT destination FROM attempts WHERE id='{UUID(attempt)}' AND state='dispatching'")


def replay(db, container):
    data = sample()
    del data["daily"]
    record, = data["reports"]
    target = record["name"], record["digest"], record["platform"]
    items = [finding(f"ADV-{i}", "example", "HIGH", "1.1") for i in range(49)]
    record["report"]["Results"][0]["Vulnerabilities"] = items
    data["reports"] = [deepcopy(record) for _ in range(6)]
    policy = json.dumps(dict(exceptions=[]))
    context = binding(data, NOW, policy)
    expected = dict(daily=[target_key(target)], runtime=[target_key(target)])
    daily = daily_snapshot("pilot", data, {target}, [record], NOW, policy)
    runtime = runtime_snapshot("pilot", data, NOW, policy)
    require(db(f"SELECT open_intake(1,'pilot',{literal(context)},{literal(expected)},"
               "clock_timestamp()+interval '1 hour')") == "t")

    def submit(source, snapshot):
        return db(f"SELECT ingest(1,'pilot','{source}',{literal(context)},{literal(snapshot)})")

    require(submit("daily", daily) == "collecting")
    require(not db("SELECT claim(1,'pilot','release')"))
    require(submit("runtime", runtime) == "sealed")
    count = int(db("SELECT jsonb_array_length(findings) FROM intakes WHERE batch='pilot'"))
    require(count == len(items))

    provider = Provider()
    for destination in ("repo", "alerts"):
        attempt = db("SELECT claim(1,'pilot','release')")
        require(attempt and db(f"SELECT dispatch(1,'{attempt}')") == "t")
        require(submit("daily", daily) == "sealed" and submit("runtime", runtime) == "sealed")
        require(not db("SELECT claim(1,'pilot','release')"))
        receipt = provider.send(1, attempt, destination)
        require(restart(container, attempt) == destination)
        require(provider.confirm(db, 1, attempt, destination, receipt))
    require(not db("SELECT claim(1,'pilot','release')"))
    require([effect[2] for effect in provider.effects] == ["repo", "alerts"])
    changed = deepcopy(record)
    changed["report"]["Results"][0]["Vulnerabilities"][0]["VulnerabilityID"] = "ADV-replaced"
    require(submit("daily", daily_snapshot("pilot", data, {target}, [changed], NOW, policy)) == "held")
    require(db("SELECT claim(1,'pilot','health')"))
    return dict(runtime_rows=len(items) * len(data["reports"]), findings=count, issues=1, alerts=1)


def main():
    with postgres() as container:
        start = monotonic()
        db = partial(query, container, "postgres")
        for schema in ("runtime_notice.sql", "runtime_intake.sql"):
            db(Path(__file__).with_name(schema).read_text())
        db("CREATE DATABASE cases TEMPLATE postgres")
        exercise(partial(query, container, "cases"))
        totals = replay(db, container)
        totals["elapsed_ms"] = round((monotonic() - start) * 1000)
    print(json.dumps(totals, sort_keys=True))


if __name__ == "__main__":
    main()
