import json
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from functools import partial
from pathlib import Path
import re
import subprocess
from threading import Barrier, Lock
from time import monotonic, sleep

from image_scan import compose_services
from runtime_inventory import require
from runtime_notice_cases import exercise


def docker(*args, stdin=None, timeout=30, stderr=None):
    return subprocess.run(["docker", *args], input=stdin, check=True, text=True,
                          stdout=subprocess.PIPE, stderr=stderr, timeout=timeout).stdout.strip()


def query(container, database, sql, stderr=None):
    return docker("exec", "-i", container, "psql", "-XqAt", "-v", "ON_ERROR_STOP=1",
                  "-h", "/tmp", "-d", database, stdin=sql, stderr=stderr)


@contextmanager
def postgres(*, private=False):
    image = compose_services("infra/docker")["postgres"]["image"]
    require(re.fullmatch(r"postgres:18\.[^@]+@sha256:[0-9a-f]{64}", image))
    logging = " -c log_min_error_statement=panic -c log_min_messages=panic" if private else ""
    container = docker("run", "--rm", "-d", "--network", "none", "--user", "postgres",
                       "--memory", "512m", "--cpus", "1", "--tmpfs", "/tmp:mode=1777",
                       "--entrypoint", "sh", image, "-ec",
                       "initdb -D /tmp/data --auth-local=trust --auth-host=reject >/dev/null && "
                       "exec postgres -D /tmp/data -k /tmp -c listen_addresses='' -c log_statement=none" + logging,
                       timeout=180)
    try:
        deadline = monotonic() + 40
        while docker("exec", container, "sh", "-c",
                     "pg_isready -q -h /tmp && echo ready || echo waiting") != "ready":
            require(monotonic() < deadline)
            sleep(0.2)
        yield container
    finally:
        docker("rm", "-f", container)


class Provider:
    def __init__(self):
        self.lock = Lock()
        self.enabled_epoch = 1
        self.effects = []

    def stop(self):
        with self.lock:
            self.enabled_epoch = None

    def send(self, epoch, attempt, destination):
        with self.lock:
            if self.enabled_epoch != epoch or not destination:
                return None
            receipt = f"object-{len(self.effects) + 1}"
            self.effects.append((epoch, attempt, destination, receipt))
            return receipt

    def confirm(self, db, epoch, attempt, destination, receipt):
        with self.lock:
            if self.enabled_epoch != epoch or (epoch, attempt, destination, receipt) not in self.effects:
                return False
        provider = "github" if destination == "repo" else "discord"
        return db(f"SELECT confirm({epoch},'{attempt}','{provider}','{destination}','{receipt}')") == "t"


def publish(db, provider, batch, destination):
    attempt = db(f"SELECT claim(1,'{batch}','inventory')")
    if not attempt or db(f"SELECT dispatch(1,'{attempt}')") != "t":
        return
    committed = db(f"SELECT destination FROM attempts WHERE id='{attempt}' AND state='dispatching'")
    if committed == destination:
        provider.send(1, attempt, destination)


def race(db, provider, destination):
    ready = Barrier(2, timeout=10)

    def worker():
        ready.wait()
        publish(db, provider, "provider", destination)

    with ThreadPoolExecutor(max_workers=2) as pool:
        futures = [pool.submit(worker) for _ in range(2)]
        for future in futures:
            future.result()


def unavailable(container, db, provider):
    db("ALTER DATABASE snapshot ALLOW_CONNECTIONS false")
    try:
        publish(partial(query, container, "snapshot", stderr=subprocess.PIPE), provider, "provider", "repo")
    except subprocess.CalledProcessError as error:
        require(error.returncode == 2 and "not currently accepting connections" in error.stderr)
    else:
        raise AssertionError("unavailable authority accepted a claim")
    finally:
        db("ALTER DATABASE snapshot ALLOW_CONNECTIONS true")
    require(not provider.effects)


def recovery(container):
    db = partial(query, container, "postgres")
    provider = Provider()
    for batch in ("provider", "missing", "lost"):
        require(db(f"""SELECT plan(1,'{batch}','["inventory"]',true)""") == "t")
    db("CREATE DATABASE snapshot TEMPLATE postgres")
    db("BEGIN; SELECT claim(1,'provider','inventory')")
    require(db("SELECT count(*) FROM attempts") == "0")
    unavailable(container, db, provider)
    race(db, provider, "repo")
    require(len(provider.effects) == 1)
    epoch, issue, destination, receipt = provider.effects[0]
    publish(db, provider, "provider", "repo")
    require(db(f"SELECT dispatch(1,'{issue}')") == "f")
    require(db("SELECT count(*) FROM attempts WHERE state='confirmed'") == "0")
    require(provider.confirm(db, epoch, issue, destination, receipt))
    race(db, provider, "alerts")
    require(len(provider.effects) == 2)
    _, alert, channel, message = provider.effects[1]
    publish(db, provider, "missing", None)
    waiting = db("SELECT id FROM attempts WHERE batch='missing'")
    require(waiting and not provider.confirm(db, 1, waiting, channel, message))
    require(not provider.confirm(db, 1, alert, channel, receipt))
    require(provider.confirm(db, 1, alert, channel, message))
    publish(db, provider, "provider", "alerts")
    publish(db, provider, "missing", "alerts")

    def lose_reply(sql):
        value = db(sql)
        if "dispatch(" in sql:
            require(value == "t")
            raise TimeoutError
        return value

    try:
        publish(lose_reply, provider, "lost", "alerts")
    except TimeoutError:
        pass
    else:
        raise AssertionError("dispatch reply was not lost")
    publish(db, provider, "lost", "alerts")
    pending = int(db("SELECT count(*) FROM attempts WHERE state='dispatching'"))
    require(pending == 2)
    require(db("SELECT count(*) FROM attempts WHERE state='confirmed'") == "2")
    provider.stop()
    restored = partial(query, container, "snapshot")
    require(restored("SELECT count(*) FROM attempts") == "0")
    require(provider.send(1, waiting, "alerts") is None)
    restored("UPDATE authority SET epoch=2")
    require(not restored("SELECT claim(1,'provider','inventory')"))
    fresh = restored("SELECT claim(2,'provider','inventory')")
    require(fresh and fresh != issue and restored(f"SELECT dispatch(2,'{fresh}')") == "t")
    require(restored(f"SELECT confirm(1,'{issue}','github','repo','{receipt}')") == "f")
    require(not provider.confirm(restored, 2, fresh, "repo", receipt))
    require(provider.send(2, fresh, "repo") is None)
    require([effect[2] for effect in provider.effects] == ["repo", "alerts"])
    require(restored("SELECT count(*) FROM attempts WHERE state='confirmed'") == "0")
    return dict(simulated_issues=1, simulated_alerts=1, pending_before_restore=pending, restore_disabled=True)


def main():
    schema = Path(__file__).with_name("runtime_notice.sql").read_text()
    with postgres() as container:
        start = monotonic()
        db = partial(query, container, "postgres")
        db("CREATE DATABASE races")
        races = partial(query, container, "races")
        races(schema)
        exercise(races)
        db(schema)
        result = recovery(container)
        result["elapsed_ms"] = round((monotonic() - start) * 1000)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
