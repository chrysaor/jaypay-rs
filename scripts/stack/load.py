#!/usr/bin/env python3
import argparse
import concurrent.futures
import contextlib
import json
import math
import os
import platform
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

import compose_probe
import local_cluster
import samples as taken
import traffic as base

SCENARIOS = ("top_up", "payment", "remittance")
STACKS = ("compose", "kubernetes")
FOLLOWED_SHARE = 0.95
BUSY_SHARE = 0.9
BACKLOG_SECONDS = 5
CALLERS_WAITING = 2
OPEN_SECONDS = 30
FULL_SHARE = 0.95
WORKERS = 512
SAMPLE_SECONDS = 3
DRAIN_POLL_SECONDS = 2
FINAL = {
    "top_up": ({"SUCCEEDED"}, {"PENDING", "ROLLBACK_UNCONFIRMED"}),
    "payment": (base.PAYER_PAID, {"REQUESTED"}),
    "remittance": ({"COMPLETED"}, base.OPEN_REMITTANCE),
}
SERVICES = ("money-service", "wallet-service", "banking-service", "membership-service", "payment-service", "remittance-service")
AMOUNT = {"top_up": 1000, "payment": 10, "remittance": 10}


def percentile(values, share):
    if not values:
        return None
    ordered = sorted(values)
    return ordered[max(0, math.ceil(share * len(ordered)) - 1)]


def offsets(rate, duration):
    return [index / rate for index in range(int(rate * duration))]


def outcome(scenario, state):
    completed, open_states = FINAL[scenario]
    if state in completed:
        return "completed"
    if state is None:
        return "notTaken"
    if state in open_states:
        return "unfinished"
    return "failed"


def summary(rate, duration, samples):
    completed = [sample for sample in samples if sample["outcome"] == "completed" and sample["seconds"] is not None]
    took = [sample["seconds"] for sample in completed]
    in_time = sum(1 for sample in completed if sample["done"] is not None and sample["done"] <= duration)
    rounded = lambda value: None if value is None else round(value, 3)
    return {
        "rate": rate,
        "seconds": duration,
        "offered": len(samples),
        "completed": len(completed),
        "completedRate": round(in_time / duration, 2),
        "p50": rounded(percentile(took, 0.5)),
        "p95": rounded(percentile(took, 0.95)),
        "p99": rounded(percentile(took, 0.99)),
        "failed": sum(1 for sample in samples if sample["outcome"] == "failed"),
        "unfinished": sum(1 for sample in samples if sample["outcome"] == "unfinished"),
        "notTaken": sum(1 for sample in samples if sample["outcome"] == "notTaken"),
        "sentLate": rounded(max((sample["late"] for sample in samples), default=0)),
    }


def followed(step):
    return step["completedRate"] >= FOLLOWED_SHARE * step["rate"] and step["failed"] == 0 and step["unfinished"] == 0 and step["notTaken"] == 0


def unnamed_answers(answers):
    found = {}
    for answer in answers:
        body = answer.get("body") or ""
        try:
            parsed = json.loads(body)
        except ValueError:
            parsed = None
        code = parsed.get("code") or parsed.get("error") if isinstance(parsed, dict) else body[:60]
        name = f"{answer['call']}: {answer['status']} {code or ''}".rstrip()
        found[name] = found.get(name, 0) + 1
    return found


def answers_not_taken(answers):
    found = {}
    for answer in answers:
        name = "no answer" if answer is None else str(answer)
        found[name] = found.get(name, 0) + 1
    return found


def highest_followed(steps):
    held = None
    for step in steps:
        if not followed(step):
            break
        held = step
    return held


def saturated(evidence, rate):
    found = []
    for service, pool in sorted(evidence.get("pools", {}).items()):
        if pool.get("pending", 0) >= CALLERS_WAITING or pool.get("timeouts", 0) > 0:
            found.append(f"the connection pool of {service}: {pool.get('pending', 0):g} callers waited at once and {pool.get('timeouts', 0):g} got no connection, of {pool.get('max', 0):g} connections")
    for name, container in sorted(evidence.get("containers", {}).items()):
        if container["cores"] > 0 and container["cpu"] >= BUSY_SHARE * container["cores"] * 100:
            found.append(f"the CPU of {name}: {container['cpu']:g}% of {container['cores']:g} cores")
        if container.get("killed") or container.get("memory", 0) >= FULL_SHARE * 100:
            used = "its use was not read" if container.get("memoryBytes") == 0 else f"{container.get('memory', 0):g}% of it used"
            found.append(f"the memory limit of {name}: {used}{', and a process of it was killed or it started again' if container.get('killed') else ''}")
    for service, seconds in sorted(evidence.get("oldestTransaction", {}).items()):
        if seconds >= OPEN_SECONDS:
            found.append(f"a transaction in the database of {service} was open for {seconds:g} seconds, so dead rows stayed")
    backlog = evidence.get("outbox", 0)
    if backlog >= BACKLOG_SECONDS * rate:
        found.append(f"the senders of the outbox of money-service: {backlog:g} messages waited at once, more than the requests of {BACKLOG_SECONDS} seconds")
    return found


def render(report):
    lines = [f"load {report['run']}: {report['scenario']} on {report['machine']}"]
    lines.append(f"{'rate':>6} {'done/s':>7} {'p50':>7} {'p95':>7} {'p99':>7} {'failed':>6} {'open':>5} {'not taken':>9}  follows")
    for step in report["steps"]:
        cell = lambda value: "-" if value is None else f"{value:g}"
        lines.append(f"{step['rate']:>6g} {step['completedRate']:>7g} {cell(step['p50']):>7} {cell(step['p95']):>7} {cell(step['p99']):>7} {step['failed']:>6} {step['unfinished']:>5} {step['notTaken']:>9}  {'yes' if followed(step) else 'no'}")
    held = report["highestFollowed"]
    lines.append(f"highest rate followed: {'none' if held is None else format(held, 'g')} a second")
    for step in report["steps"]:
        for name in step["saturated"]:
            lines.append(f"at {step['rate']:g} a second: {name}")
        if step.get("throttled", 0) > 0:
            lines.append(f"at {step['rate']:g} a second: the gateway answered 429 to {step['throttled']} requests, which waited and were sent again, so the step was not sent at its rate")
        for name, count in sorted(step.get("refused", {}).items()):
            lines.append(f"at {step['rate']:g} a second: {count} answered {name}")
        for name, count in sorted(step.get("unnamed", {}).items()):
            lines.append(f"at {step['rate']:g} a second: {count} answers of {name}")
        lines.extend(taken.told(step))
    lines.append(f"money after the run: {'the wallets and the ledger agree' if report['money']['ok'] else 'THE WALLETS AND THE LEDGER DO NOT AGREE'}, {report['money']['detail']}")
    return "\n".join(lines)


def compose(compose_file, *command):
    return subprocess.run(["docker", "compose", "-f", compose_file, *command], capture_output=True, text=True, check=False).stdout


def rows(compose_file, database, sql):
    container = compose(compose_file, "ps", "-q", "postgres").strip()
    out = subprocess.run(["docker", "exec", container, "psql", "-U", "jaypay", "-d", database, "-tA", "-F", "\t", "-c", sql], capture_output=True, text=True, check=False)
    if out.returncode != 0:
        raise base.ConfigError(f"psql on {database} failed: {out.stderr.strip()[:200]}")
    return [line.split("\t") for line in out.stdout.splitlines() if line]


def measured(prometheus, query):
    url = f"{prometheus}/api/v1/query?{urllib.parse.urlencode({'query': query})}"
    try:
        with urllib.request.urlopen(url, timeout=10) as reply:
            result = json.load(reply)["data"]["result"]
    except (urllib.error.URLError, OSError, ValueError, KeyError):
        return {}
    return {sample["metric"].get("service", ""): float(sample["value"][1]) for sample in result}


class Containers:
    def __init__(self):
        self.busiest = {}
        self.fullest = {}
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)

    def watch(self):
        while not self.stopped.is_set():
            out = subprocess.run(["docker", "stats", "--no-stream", "--format", "{{.Name}}\t{{.CPUPerc}}\t{{.MemPerc}}"], capture_output=True, text=True, check=False)
            for line in out.stdout.splitlines():
                name, cpu, memory = (line.split("\t") + ["", ""])[:3]
                try:
                    self.busiest[name] = max(self.busiest.get(name, 0.0), float(cpu.rstrip("%")))
                    self.fullest[name] = max(self.fullest.get(name, 0.0), float(memory.rstrip("%")))
                except ValueError:
                    continue
            self.stopped.wait(SAMPLE_SECONDS)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopped.set()
        self.thread.join(timeout=30)


def kills_of(names):
    kills = {}
    for name in names:
        out = subprocess.run(["docker", "exec", name, "cat", "/sys/fs/cgroup/memory.events"], capture_output=True, text=True, check=False).stdout
        counted = [line.split()[1] for line in out.splitlines() if line.startswith("oom_kill ")]
        restarts = subprocess.run(["docker", "inspect", "--format", "{{.RestartCount}}", name], capture_output=True, text=True, check=False).stdout.strip()
        kills[name] = (int(counted[0]) if counted and counted[0].isdigit() else 0) + (int(restarts) if restarts.isdigit() else 0)
    return kills


def cores_of(names):
    host = float(subprocess.run(["docker", "info", "--format", "{{.NCPU}}"], capture_output=True, text=True, check=False).stdout.strip() or 0)
    limits = {}
    for name in names:
        nano = subprocess.run(["docker", "inspect", "--format", "{{.HostConfig.NanoCpus}}", name], capture_output=True, text=True, check=False).stdout.strip()
        limits[name] = float(nano) / 1e9 if nano.isdigit() and int(nano) > 0 else host
    return limits


class ComposeWatch:
    def __init__(self, compose_file):
        self.watched = [name for name in compose(compose_file, "ps", "--format", "{{.Name}}").split() if name]
        self.kills_before = kills_of(self.watched)
        postgres = compose(compose_file, "ps", "-q", "postgres").strip()
        image = subprocess.run(["docker", "inspect", "--format", "{{.Config.Image}}", postgres], capture_output=True, text=True, check=False).stdout.strip()
        self.ids = {}
        for name in self.watched:
            if any(service in name for service in SERVICES) or name.endswith("postgres-1"):
                found = subprocess.run(["docker", "inspect", "--format", "{{.Id}}", name], capture_output=True, text=True, check=False).stdout.strip()
                if found:
                    self.ids[found] = name
        self.sampled = Containers()
        self.activity = taken.watched_activity(postgres)
        self.machine = taken.watched_machine(image, list(self.ids))
        self.entered = contextlib.ExitStack()

    @property
    def activity_lines(self):
        return self.activity.lines

    @property
    def machine_lines(self):
        return self.machine.lines

    def __enter__(self):
        with contextlib.ExitStack() as entered:
            for each in (self.sampled, self.activity, self.machine):
                entered.enter_context(each)
            self.entered = entered.pop_all()
        return self

    def __exit__(self, *raised):
        return self.entered.__exit__(*raised)

    def containers(self):
        kills = {name: count - self.kills_before.get(name, 0) for name, count in kills_of(self.watched).items()}
        busiest, fullest = self.sampled.busiest, self.sampled.fullest
        names = [name for name in busiest if name.startswith("jaypay-")]
        cores = cores_of(names)
        return {name: {"cpu": busiest[name], "cores": cores[name], "memory": fullest.get(name, 0.0), "killed": kills.get(name, 0) > 0} for name in names}

    def also(self, begun, duration):
        return {}


class Compose:
    def __init__(self, compose_file):
        self.compose_file = compose_file

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def rows(self, database, sql):
        return rows(self.compose_file, database, sql)

    def watch(self):
        return ComposeWatch(self.compose_file)

    def capacity(self):
        return subprocess.run(["docker", "info", "--format", "{{.NCPU}} CPUs and {{.MemTotal}} bytes for Docker"], capture_output=True, text=True, check=False).stdout.strip()

    def ledger(self, traffic):
        return traffic.internal("/ledger/reconciliation?freshness=strict")


class Load:
    def __init__(self, args, traffic, stack):
        self.args = args
        self.stack = stack
        self.traffic = traffic
        self.members = []
        self.merchant = None
        self.sent = 0

    def prepare(self):
        self.traffic.log(f"signs {self.args.members} members up")
        self.members = [self.traffic.join("customer") for _ in range(self.args.members)]
        self.signing_in = [threading.Lock() for _ in self.members]
        if self.args.scenario == "top_up":
            return
        if self.args.scenario == "payment":
            self.merchant = self.traffic.join("merchant")
        since = self.clock()
        ops = [self.traffic.top_up(member, None) for member in self.members]
        self.wait_for([op.request_id for op in ops], since)
        if self.args.scenario == "payment":
            self.wait_for_the_merchant()

    def wait_for_the_merchant(self):
        deadline = time.monotonic() + self.args.settle_timeout
        while time.monotonic() < deadline:
            op = self.traffic.pay(self.members[0], self.merchant, AMOUNT["payment"], None)
            if op.answer in base.PAYER_PAID:
                return
            time.sleep(DRAIN_POLL_SECONDS)
        raise base.ConfigError("payment-service did not take a payment of the new merchant in time")

    def clock(self):
        return float(self.stack.rows("money", "SELECT extract(epoch FROM now())")[0][0])

    def top_ups(self, ids, since):
        if not ids:
            return {}
        wanted = set(ids)
        found = self.stack.rows(
            "wallet",
            "SELECT id, extract(epoch FROM started_at), coalesce(extract(epoch FROM ended_at)::text, ''), "
            "CASE WHEN state -> 'stage' = '\"Recharged\"' THEN 'SUCCEEDED' WHEN state -> 'stage' ? 'ReviewNeeded' THEN 'ROLLBACK_UNCONFIRMED' WHEN ended_at IS NULL THEN 'PENDING' ELSE 'FAILED' END "
            f"FROM outlast_saga WHERE kind = 'top-up' AND started_at >= to_timestamp({since:.3f})",
        )
        return {request_id: (float(started), float(ended) if ended else None, status) for request_id, started, ended, status in found if request_id in wanted}

    def wait_for(self, ids, since):
        deadline = time.monotonic() + self.args.settle_timeout
        while True:
            found = self.top_ups(ids, since)
            if len(found) == len(ids) and all(ended is not None for _, ended, _ in found.values()):
                return found
            if time.monotonic() >= deadline:
                return found
            time.sleep(DRAIN_POLL_SECONDS)

    def send(self, index):
        member = self.members[index % len(self.members)]
        started = time.monotonic()
        try:
            with self.signing_in[index % len(self.members)]:
                self.traffic.access(member)
            started = time.monotonic()
            if self.args.scenario == "top_up":
                op = self.traffic.top_up(member, None)
            elif self.args.scenario == "payment":
                op = self.traffic.pay(member, self.merchant, AMOUNT["payment"], None)
            else:
                op = self.traffic.remit(member, AMOUNT["remittance"], None, to_member=self.members[(index + 1) % len(self.members)])
        except (base.ConfigError, OSError, SystemExit) as error:
            self.traffic.log(f"a request got no answer: {str(error)[:160]}")
            op = None
        return op, started, time.monotonic()

    def step(self, rate):
        duration = self.args.step_seconds
        self.traffic.log(f"{rate:g} {self.args.scenario} a second for {duration:g} seconds")
        commits_before = self.commits()
        unnamed_before = len(self.traffic.answers)
        throttled_before = self.traffic.http.throttled
        since = self.clock()
        watch = self.stack.watch()
        sent = []
        once_before = self.once()
        with watch, concurrent.futures.ThreadPoolExecutor(max_workers=WORKERS) as pool:
            begun = time.monotonic()
            for index, offset in enumerate(offsets(rate, duration)):
                time.sleep(max(0, begun + offset - time.monotonic()))
                late = time.monotonic() - begun - offset
                sent.append((pool.submit(self.send, self.sent + index), late))
            answers = [(future.result(), late) for future, late in sent]
            self.sent += len(sent)
            ended = time.monotonic()
            stored = self.wait_for([op.request_id for (op, _, _), _ in answers if op is not None], since) if self.args.scenario == "top_up" else {}
        window = max(int(time.monotonic() - begun) + 15, 30)
        samples = []
        first = min((started for started, _, _ in stored.values()), default=None)
        for (op, started, answered), late in answers:
            if op is None:
                samples.append({"outcome": "failed", "seconds": None, "done": None, "late": late})
            elif self.args.scenario == "top_up":
                at, done, state = stored.get(op.request_id, (None, None, None))
                finished = done is not None
                samples.append({"outcome": outcome("top_up", state if finished or state is None else "PENDING"), "seconds": done - at if finished else None, "done": done - first if finished else None, "late": late})
            else:
                samples.append({"outcome": outcome(self.args.scenario, op.answer if op.answer in base.STORED_STATES else "REFUSED"), "seconds": answered - started, "done": answered - begun, "late": late})
        result = summary(rate, duration, samples)
        refused = {}
        for (op, _, _), _ in answers:
            name = "no answer" if op is None else str(op.answer)
            if self.args.scenario != "top_up" and outcome(self.args.scenario, name if name in base.STORED_STATES else "REFUSED") == "failed":
                refused[name] = refused.get(name, 0) + 1
        if self.args.scenario == "top_up":
            refused = answers_not_taken(op.answer for (op, _, _), _ in answers if op is not None and op.request_id not in stored)
        result["refused"] = refused
        result["unnamed"] = unnamed_answers(self.traffic.answers[unnamed_before:])
        result["throttled"] = self.traffic.http.throttled - throttled_before
        result["evidence"] = self.evidence(watch.containers(), window, commits_before, ended - begun)
        result["saturated"] = saturated(result["evidence"], rate)
        done = [sample["done"] for sample in samples if sample["outcome"] == "completed" and sample["done"] is not None]
        result["falls"] = taken.falls(done, rate, duration)
        result["samples"] = {**self.sampled(watch.activity_lines, watch.machine_lines, begun, duration, watch.ids, result["falls"], once_before, window), **watch.also(begun, duration)}
        self.traffic.log(f"{result['completedRate']:g} completed a second, p95 {result['p95']}, {result['failed']} failed, {result['unfinished']} unfinished, {result['notTaken']} not taken")
        return result

    def once(self):
        found = {}
        for name, sql in taken.ONCE_A_STEP.items():
            try:
                values = self.stack.rows("postgres", sql)[0]
                found[name] = dict(zip(taken.ONCE_A_STEP_NAMES[name], (float(value) for value in values)))
            except (base.ConfigError, IndexError, ValueError):
                found[name] = {}
        try:
            parts = self.stack.rows("money", "SELECT name, coalesce(lease_token::text, ''), applied, failures FROM outlast_projection ORDER BY name")
            found["reader"] = {name: {"lease": lease, "applied": float(applied), "failures": float(failures)} for name, lease, applied, failures in parts}
        except (base.ConfigError, ValueError):
            found["reader"] = {}
        return found

    def sampled(self, activity_lines, machine_lines, begun, duration, ids, falls, once_before, window):
        activity = [sample for sample in taken.activity_samples(activity_lines, begun) if 0 <= sample["at"] <= duration]
        pressure, memory = taken.machine_samples(machine_lines, begun, ids)
        pressure = [sample for sample in pressure if 0 <= sample["at"] <= duration]
        silent = taken.gaps([sample["at"] for sample in activity])
        once_after = self.once()
        prometheus = self.args.prometheus.rstrip("/")
        chosen = "|".join(SERVICES)
        ask = lambda query: measured(prometheus, query)
        reader = {}
        for name, part in once_after["reader"].items():
            before = once_before["reader"].get(name, part)
            reader[name] = {"applied": part["applied"] - before["applied"], "failures": part["failures"] - before["failures"], "takenOver": before["lease"] not in ("", part["lease"])}
        found = {
            "postgresSamples": len(activity),
            "postgresSilent": silent,
            "postgresBusiest": taken.busiest(activity),
            "postgres": {name: taken.difference(once_before[name], once_after[name]) for name in taken.ONCE_A_STEP},
            "pressureMs": {name: round(value / 1000, 1) for name, value in taken.difference(pressure[0], pressure[-1]).items() if name != "at"} if pressure else {},
            "memory": {name: taken.highest(found) for name, found in memory.items() if found},
            "service": {
                "workAtOnce": ask(f'max by (service) (max_over_time(http_work_at_once{{service=~"{chosen}"}}[{window}s]))'),
                "refused": ask(f'sum by (service) (increase({{__name__=~"http_work_refused(_total)?",service=~"{chosen}"}}[{window}s]))'),
                "idleConnections": ask(f'min by (service) (min_over_time(db_pool_connections_idle{{service=~"{chosen}"}}[{window}s]))'),
                "waitForAConnectionP99": ask(f'histogram_quantile(0.99, sum by (service, le) (increase(db_pool_wait_seconds_bucket{{service=~"{chosen}"}}[{window}s])))'),
            },
            "reader": {
                "parts": reader,
                "eventsBehind": ask(f'max by (service) (max_over_time(jaypay_recharge_notice_events_behind[{window}s]))'),
                "oldestEventSeconds": ask(f'max by (service) (max_over_time(jaypay_recharge_notice_oldest_event_age_seconds[{window}s]))'),
            },
        }
        kept = [(fall["from"], fall["seconds"]) for fall in falls] + [(gap["from"], gap["seconds"]) for gap in silent]
        if kept:
            start = min(at for at, _ in kept)
            seconds = max(at + length for at, length in kept) - start
            found["around"] = {
                "from": start,
                "seconds": seconds,
                "postgres": taken.around(activity, start, seconds),
                "pressure": taken.around(pressure, start, seconds),
                "memory": {name: taken.around(found, start, seconds) for name, found in memory.items()},
            }
        return found

    def money(self):
        status, ledger = self.stack.ledger(self.traffic)
        if status != 200 or not isinstance(ledger, dict):
            return {"ok": False, "detail": f"GET /ledger/reconciliation answered {status}"}
        counted = {name: ledger.get(name) for name in ("difference", "unbalancedEntries", "mismatchedWalletCount")}
        return {"ok": all(value == 0 for value in counted.values()), "detail": ", ".join(f"{name} {value}" for name, value in counted.items())}

    def commits(self):
        found = self.stack.rows("postgres", "SELECT datname, xact_commit FROM pg_stat_database WHERE datname IN ('money', 'wallet', 'banking', 'membership', 'payment', 'remittance')")
        return {name: int(count) for name, count in found}

    def evidence(self, containers, window, commits_before, seconds):
        prometheus = self.args.prometheus.rstrip("/")
        chosen = "|".join(SERVICES)
        pending = measured(prometheus, f'max by (service) (max_over_time(db_pool_connections_pending{{service=~"{chosen}"}}[{window}s]))')
        active = measured(prometheus, f'max by (service) (max_over_time(db_pool_connections_active{{service=~"{chosen}"}}[{window}s]))')
        most = measured(prometheus, f'max by (service) (db_pool_connections_max{{service=~"{chosen}"}})')
        timeouts = measured(prometheus, f'sum by (service) (increase({{__name__=~"db_pool_timeouts(_total)?",service=~"{chosen}"}}[{window}s]))')
        backlog = measured(prometheus, f'max by (service) (max_over_time(jaypay_outbox_messages{{service="money-service"}}[{window}s]))')
        oldest = measured(prometheus, f'max by (service) (max_over_time(db_oldest_transaction_seconds{{service=~"{chosen}"}}[{window}s]))')
        busiest = sorted(containers, key=lambda name: -containers[name]["cpu"])[:8]
        after = self.commits()
        dead = self.stack.rows("money", "SELECT coalesce(n_dead_tup, 0), coalesce(n_live_tup, 0) FROM pg_stat_user_tables WHERE relname = 'outlast_outbox'")
        return {
            "pools": {service: {"pending": pending.get(service, 0), "active": active.get(service, 0), "max": most.get(service, 0), "timeouts": round(timeouts.get(service, 0), 1)} for service in SERVICES if service in most},
            "containers": {name: container for name, container in containers.items() if name in busiest or container["memory"] >= FULL_SHARE * 100 or container["killed"]},
            "outbox": backlog.get("money-service", 0),
            "oldestTransaction": {service: round(seconds, 1) for service, seconds in sorted(oldest.items())},
            "commitsASecond": {name: round((after.get(name, 0) - before) / seconds, 1) for name, before in commits_before.items()},
            "outboxDeadRows": int(dead[0][0]) if dead else None,
        }


def machine(stack):
    return f"{platform.system()} {platform.machine()}, {os.cpu_count()} CPUs, {stack.capacity()}"


def arguments(argv):
    here = os.path.dirname(os.path.abspath(__file__))
    parser = argparse.ArgumentParser(description="Start one flow of JayPay at a fixed rate that goes up step by step, and report what the stack completed.")
    parser.add_argument("--scenario", choices=SCENARIOS, default="top_up")
    parser.add_argument("--rates", default="2,5,10,20,40,80")
    parser.add_argument("--step-seconds", dest="step_seconds", type=float, default=60)
    parser.add_argument("--members", type=int, default=40)
    parser.add_argument("--settle-timeout", dest="settle_timeout", type=float, default=180)
    parser.add_argument("--every-step", dest="every_step", action="store_true")
    parser.add_argument("--stack", choices=STACKS, default="compose")
    parser.add_argument("--web", default=os.environ.get("TRAFFIC_WEB_URL", "http://localhost:8090"))
    parser.add_argument("--admin", default=os.environ.get("TRAFFIC_ADMIN_URL", "http://localhost:8091"))
    parser.add_argument("--settlement", default=os.environ.get("TRAFFIC_SETTLEMENT_URL", "http://localhost:8097"))
    parser.add_argument("--prometheus", default="http://localhost:9090")
    parser.add_argument("--compose-file", dest="compose_file", default=os.path.join(here, "../../infra/docker/compose.yaml"))
    parser.add_argument("--compose-project", dest="compose_project", default=os.environ.get("TRAFFIC_COMPOSE_PROJECT", compose_probe.default_project()))
    parser.add_argument("--business-zone", dest="business_zone", default=os.environ.get("TRAFFIC_BUSINESS_ZONE", "Asia/Tokyo"))
    parser.add_argument("--env-file", dest="env_file")
    parser.add_argument("--out", default="build/load")
    args = parser.parse_args(argv)
    args.env = base.read_env_file(args.env_file)
    args.money_url = None
    try:
        args.rate_steps = [float(rate) for rate in args.rates.split(",")]
    except ValueError:
        parser.error("--rates is a list of numbers, such as 2,5,10")
    if not args.rate_steps or any(rate <= 0 for rate in args.rate_steps) or args.step_seconds <= 0 or args.members < 2:
        parser.error("--rates and --step-seconds are above 0, and --members is at least 2")
    return args


def main(argv):
    args = arguments(argv)
    here = os.path.dirname(os.path.abspath(__file__))
    try:
        with open(os.path.join(here, "traffic.json")) as file:
            config = base.load_config(json.load(file), {"settle_timeout": args.settle_timeout})
        config.amounts["top_up"] = AMOUNT["top_up"] if args.scenario == "top_up" else config.amounts["top_up"]
        with local_cluster.Cluster(os.path.normpath(os.path.join(here, "../..")), args) if args.stack == "kubernetes" else Compose(args.compose_file) as stack:
            traffic = base.Traffic(config, args)
            load = Load(args, traffic, stack)
            load.prepare()
            steps = []
            for rate in args.rate_steps:
                steps.append(load.step(rate))
                if not followed(steps[-1]) and not args.every_step:
                    break
            money = load.money()
            described = machine(stack)
    except base.ConfigError as error:
        print(f"load: {error}", file=sys.stderr)
        return 2
    held = highest_followed(steps)
    report = {
        "run": traffic.run_id,
        "scenario": args.scenario,
        "machine": described,
        "members": args.members,
        "steps": steps,
        "highestFollowed": None if held is None else held["rate"],
        "money": money,
    }
    os.makedirs(args.out, exist_ok=True)
    stem = os.path.join(args.out, f"load-{args.scenario}-{report['run']}")
    with open(f"{stem}.json", "w") as file:
        json.dump(report, file, indent=2, sort_keys=True)
    text = render(report)
    with open(f"{stem}.txt", "w") as file:
        file.write(text + "\n")
    print(text)
    print(f"load: the report is {stem}.json")
    return 0 if money["ok"] else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
