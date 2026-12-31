from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from copy import deepcopy
from datetime import timedelta, timezone
from functools import partial
import json
from multiprocessing import get_context
import subprocess
import sys
from threading import Barrier
from uuid import UUID

from image_scan import canonical_image
from runtime_intake import revision
from runtime_intake_replay import literal
from runtime_inventory import DIGEST, LIMIT, PLATFORMS, REPOSITORY, require
from runtime_notice_recovery import postgres, query
from runtime_reports import timestamp, validate


DIGESTS = {"child", "config", "scanner", "profile", "database"}
SLOT = {"epoch", "scope", "batch", "starts", "deadline"}


def work_key(plan, now):
    require(set(plan) == SLOT | DIGESTS | {"proof", "repo", "platform", "variant", "db"})
    require(type(plan["epoch"]) is int and plan["epoch"] > 0)
    require(all(isinstance(plan[k], str) and plan[k].strip() for k in ("scope", "batch")))
    require(all(DIGEST.fullmatch(plan[k]) for k in DIGESTS))
    repo = plan["repo"]
    image = repo + "@" + plan["child"]
    require(REPOSITORY.fullmatch(repo) and canonical_image(image) == image)
    require(plan["platform"] in PLATFORMS)
    require(plan["variant"] == ("v8" if plan["platform"] == "linux/arm64" else ""))
    start = timestamp(plan["starts"])
    require(now.utcoffset() == timedelta(0) and start.astimezone(timezone.utc).date() == now.date())
    require(start <= now < timestamp(plan["deadline"]))
    db = plan["db"]
    require(set(db) - {"DownloadedAt"} == {"Version", "UpdatedAt", "NextUpdate"})
    require(type(db["Version"]) is int and db["Version"] == 2)
    require(timestamp(db["UpdatedAt"]) <= now < timestamp(db["NextUpdate"]))
    if "DownloadedAt" in db:
        require(timestamp(db["DownloadedAt"]) <= now)
    return revision({k: v for k, v in plan.items() if k not in ("proof", "db")})


def validate_result(plan, report, now):
    work_key(plan, now)
    created = timestamp(report["CreatedAt"])
    require(max(timestamp(plan["starts"]), timestamp(plan["db"]["UpdatedAt"])) <= created <= now)
    if "DownloadedAt" in plan["db"]:
        require(timestamp(plan["db"]["DownloadedAt"]) <= created)
    image = plan["repo"] + "@" + plan["child"]
    require(report["ArtifactName"] == image)
    validate(report, image, plan["platform"], "0.76.2")
    require(all(row["Class"] in ("os-pkgs", "lang-pkgs") for row in report["Results"]))
    metadata = report["Metadata"]
    require(metadata["ImageID"] == plan["config"])
    require(metadata["ImageConfig"].get("variant", plan["variant"]) == plan["variant"])
    if "RepoDigests" in metadata:
        require(all(canonical_image(d) == image for d in metadata["RepoDigests"]))
    require(len(json.dumps(report, allow_nan=False)) <= LIMIT)


def fixture(plan, source):
    proof = dict(source=source, scope=plan["scope"], batch=plan["batch"], epoch=plan["epoch"],
                 target=[plan[k] for k in ("repo", "child", "config", "platform", "variant")],
                 granted=True, provenance=True, catalog_complete=True, history_complete=True)
    if source == "runtime":
        proof.update(uid="fixture-pod", container="fixture-container")
    return dict(plan, proof=proof)


def check_source(plan, source):
    proof = plan["proof"]
    require(isinstance(proof, dict) and set(proof) == set(fixture(plan, source)["proof"]))
    for key in ("granted", "provenance", "catalog_complete", "history_complete"):
        require(proof[key] is True)
    require(proof["source"] == source and type(proof["epoch"]) is int)
    require(all(proof[k] == plan[k] for k in ("scope", "epoch", "batch")))
    require(proof["target"] == [plan[k] for k in ("repo", "child", "config", "platform", "variant")])
    if source == "runtime":
        require(all(isinstance(proof[k], str) and proof[k].strip() for k in ("uid", "container")))


def plan_keys(requests, now):
    require(set(requests) == {"daily", "runtime"})
    keys = {s: work_key(plan, now) for s, plan in requests.items()}
    for source, plan in requests.items():
        check_source(plan, source)
    daily, runtime = requests["daily"], requests["runtime"]
    require(all(daily[k] == runtime[k] for k in SLOT) and daily["proof"] != runtime["proof"])
    if daily["database"] == runtime["database"]:
        require(daily["db"] == runtime["db"])
    return keys


class Work:
    def __init__(self, db, now):
        self.db = db
        self.requests = json.loads(db("SELECT requests FROM slot"))
        self.keys = plan_keys(self.requests, now)

    @staticmethod
    def register(db, requests, now):
        keys = plan_keys(requests, now)
        db(f"""
            BEGIN;
            CREATE TABLE slot (requests jsonb NOT NULL);
            INSERT INTO slot VALUES ({literal(requests)});
            CREATE TABLE scans (
                work text PRIMARY KEY,
                active boolean NOT NULL DEFAULT true,
                state text NOT NULL DEFAULT 'planned' CHECK (state IN ('planned','claimed','verified','held')),
                attempt uuid UNIQUE,
                launched boolean NOT NULL DEFAULT false,
                report jsonb,
                CHECK ((state = 'planned') = (attempt IS NULL)),
                CHECK ((state = 'verified') = (report IS NOT NULL))
            );
        """ + "".join(f"INSERT INTO scans(work) VALUES ('{key}');" for key in sorted(set(keys.values()))) + "COMMIT;")

    def claim(self, source):
        return self.db(f"""
            UPDATE scans SET state='claimed', attempt=gen_random_uuid()
            WHERE work='{self.keys[source]}' AND active AND state='planned' RETURNING attempt
        """)

    def dispatch(self, attempt):
        return bool(self.db(f"""
            UPDATE scans SET launched=true
            WHERE attempt='{UUID(attempt)}' AND active AND state='claimed' AND NOT launched RETURNING work
        """))

    def hold(self, attempt):
        self.db(f"""
            UPDATE scans SET state='held'
            WHERE attempt='{UUID(attempt)}' AND state='claimed'
        """)

    def retry(self, attempt, *, failed, terminated):
        if failed is not True or terminated is not True:
            return False
        return bool(self.db(f"""
            UPDATE scans SET state='planned', attempt=NULL, launched=false
            WHERE attempt='{UUID(attempt)}' AND active AND state='held' RETURNING work
        """))

    def accept(self, source, attempt, report, now):
        validate_result(self.requests[source], report, now)
        return bool(self.db(f"""
            UPDATE scans SET state='verified', report={literal(report)}
            WHERE work='{self.keys[source]}' AND active AND launched AND attempt='{UUID(attempt)}'
              AND state IN ('claimed','held') RETURNING work
        """))

    def read(self, requests, clock):
        rows = json.loads(self.db("""
            SELECT jsonb_object_agg(work, jsonb_build_array(attempt,report))
            FROM (SELECT * FROM scans WHERE active AND state='verified' ORDER BY work FOR SHARE) s
        """) or "{}")
        now = clock()
        require(requests == self.requests and plan_keys(requests, now) == self.keys)
        require(set(rows) == set(self.keys.values()))
        result = dict(accepted=len(rows))
        for source, key in self.keys.items():
            attempt, report = rows[key]
            validate_result(requests[source], report, now)
            result[source + "_id"] = attempt
            result[source] = deepcopy(report)
        return result


def exercise(daily, runtime, launch, now):
    requests = dict(daily=daily, runtime=runtime)
    start = now()
    plan_keys(requests, start)
    with postgres(private=True) as container:
        db = partial(query, container, "postgres", stderr=subprocess.PIPE)
        Work.register(db, requests, start)
        work = Work(db, now())
        barrier = Barrier(2, timeout=10)

        def compete(source):
            barrier.wait()
            return source, work.claim(source)

        with ThreadPoolExecutor(max_workers=2) as workers:
            winners = [(s, a) for s, a in workers.map(compete, requests) if a]
        require(len(winners) == len(set(work.keys.values())))
        for source, attempt in winners:
            try:
                plan = work.requests[source]
                work_key(plan, now())
                require(work.dispatch(attempt))
                require(plan_keys(requests, now()) == work.keys and requests == work.requests)
                report = launch(deepcopy(plan), attempt)
                require(work.accept(source, attempt, report, now()))
            except Exception:
                work.hold(attempt)
                raise
            require(not work.claim(source))
        result = Work(db, now()).read(requests, now)
        require(result["accepted"] == len(winners))
        return dict(result, launches=len(winners))


def resume(container, requests, attempt, now):
    work = Work(partial(query, container, "postgres", stderr=subprocess.PIPE), now)
    require(not work.claim("runtime") and not work.dispatch(attempt))
    result = work.read(requests, lambda: now)
    require(result["daily_id"] == result["runtime_id"] == attempt)
    return result["accepted"]


def replay():
    from test_runtime_plan import NOW, report_for, request

    daily, runtime = request("daily"), request("runtime")
    requests = dict(daily=daily, runtime=runtime)
    with postgres(private=True) as container:
        db = partial(query, container, "postgres", stderr=subprocess.PIPE)
        Work.register(db, requests, NOW)
        worker = Work(db, NOW)
        first = worker.claim("daily")
        require(first and worker.dispatch(first))
        db("CREATE DATABASE frozen TEMPLATE postgres")
        restarted = Work(db, NOW)
        require(not restarted.claim("runtime") and not restarted.dispatch(first))
        restarted.hold(first)
        require(not restarted.claim("daily"))
        require(not restarted.retry(first, failed=False, terminated=True))
        require(not restarted.retry(first, failed=True, terminated=False))
        require(restarted.retry(first, failed=True, terminated=True))
        second = restarted.claim("runtime")
        require(second and second != first and restarted.dispatch(second))
        report = report_for(runtime, second)
        require(not worker.accept("daily", first, report, NOW))
        restarted.hold(second)
        require(not worker.claim("daily"))
        require(restarted.accept("runtime", second, report, NOW))
        changed = deepcopy(report)
        changed["Results"][0]["Vulnerabilities"] = []
        require(not worker.accept("daily", second, changed, NOW))
        with ProcessPoolExecutor(max_workers=1, mp_context=get_context("spawn")) as pool:
            require(pool.submit(resume, container, requests, second, NOW).result(timeout=45) == 1)
        recovered = Work(db, NOW)
        require(not recovered.claim("daily") and not recovered.dispatch(second))
        result = recovered.read(requests, lambda: NOW)
        require(result["daily_id"] == result["runtime_id"] == second and result["accepted"] == 1)
        require(result["daily"] == result["runtime"] == report)
        for edits in (dict(granted=False), dict(container="new"), dict(uid="new"), dict(history_complete=False),
                      dict(provenance=False), dict(catalog_complete=False), dict(source="daily")):
            stale = dict(requests, runtime=dict(runtime, proof=dict(runtime["proof"], **edits)))
            try:
                recovered.read(stale, lambda: NOW)
            except ValueError:
                continue
            raise AssertionError("missing or disputed source accepted")
        require(recovered.read(requests, lambda: NOW)["runtime"] == report)
        db("UPDATE scans SET active=false")
        try:
            recovered.read(requests, lambda: NOW)
        except ValueError:
            pass
        else:
            raise AssertionError("retired authority returned a result")
        frozen = partial(query, container, "frozen", stderr=subprocess.PIPE)
        frozen("UPDATE scans SET active=false")
        old = Work(frozen, NOW)
        require(not old.dispatch(first) and not old.accept("daily", first, report, NOW))
        require(not old.claim("runtime"))

    def run(other):
        launches = []

        def launch(plan, attempt):
            launches.append(attempt)
            return report_for(plan, attempt)

        result = exercise(daily, other, launch, lambda: NOW)
        require(len(set(launches)) == len(launches) == result["accepted"] == result["launches"])
        require(result["daily"]["Results"] == result["runtime"]["Results"])
        return result["launches"]

    require(run(runtime) == 1)
    require(run(dict(runtime, profile="sha256:" + "3" * 64)) == 2)
    other = dict(runtime, child=runtime["config"], config=runtime["child"], platform="linux/amd64", variant="")
    require(run(fixture(other, "runtime")) == 2)
    return dict(shared_launches=1, profile_launches=2, platform_launches=2, recovered=1)


if __name__ == "__main__":
    try:
        print(json.dumps(replay(), sort_keys=True))
    except Exception:
        sys.exit("Incomplete or inconsistent local plan rehearsal")
