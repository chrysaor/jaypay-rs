import json
import os
import subprocess
import sys
import time
from pathlib import Path

import compose_probe
from rehearsal import guard

ROOT = Path(__file__).resolve().parents[3]
ENV = "build/rehearsal.env"
SHAPE = "build/rehearsal-shape.json"
BASE = "infra/docker/compose.yaml"
TWICE = ("payment-service", "money-service", "banking-service")
OFF = ("traffic-generator",)
SWITCHES = {
    "money-service": ("MONEY_PAYOUT_DISPATCH_GRANTS", "PAYOUT_DECIDING_ROUNDS"),
    "banking-service": ("BANKING_PAYOUT_ACCOUNTS", "BANKING_PREPARE_PAYOUTS", "BANKING_SIMULATE_PAYOUTS",
                        "BANKING_DELIVER_PAYOUT_EVIDENCE"),
    "payment-service": ("PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS", "PAYMENT_PREPARE_PAYOUTS"),
    "remittance-service": ("REMITTANCE_TRANSFER_PROOFS",),
}
AUDIENCES = (*compose_probe.AUDIENCES, "payment-service")
KEPT_SETTINGS = ("PATH", "HOME", "DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_CONFIG", "XDG_RUNTIME_DIR", "TMPDIR")
SEPARATOR = "\x1f"


class Failed(Exception):
    def __init__(self, command, said):
        super().__init__(f"{' '.join(command[:6])} failed: {said.strip()[-2000:]}")
        self.said = said


def settings():
    return {name: value for name, value in os.environ.items() if name in KEPT_SETTINGS}


def run(command, text=None):
    done = subprocess.run(command, input=text, cwd=ROOT, env=settings(), text=True, check=False,
                          stdin=None if text is not None else subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if done.returncode:
        raise Failed(command, done.stderr or done.stdout)
    return done.stdout


class Stack:
    def __init__(self, project=guard.PROJECT, run=run, root=ROOT):
        guard.project(project)
        self.project = project
        self.run = run
        self.root = root
        self.switches = {}
        self.sleep = time.sleep

    def compose(self, *words):
        return ["docker", "compose", "-p", self.project, "--env-file", ENV, "-f", BASE, "-f", SHAPE, *words]

    def config(self):
        return json.loads(self.run(["docker", "compose", "-p", self.project, "--env-file", "infra/docker/.env.example",
                                    "-f", BASE, "config", "--format", "json"]))["services"]

    def published_ports(self):
        return sorted({int(port["published"]) for service in self.config().values()
                       for port in service.get("ports", ()) if port.get("published")})

    def business_zone(self):
        return self.config()["payment-service"]["environment"]["BUSINESS_TIME_ZONE"]

    def shape(self):
        services = {name: {"deploy": {"replicas": count}} for names, count in ((TWICE, 2), (OFF, 0)) for name in names}
        for service, names in SWITCHES.items():
            on = self.switches.get(service, ())
            services.setdefault(service, {})["environment"] = {name: "true" if name in on else "false" for name in names}
        (self.root / SHAPE).write_text(json.dumps({"services": services}, indent=2) + "\n")

    def secrets(self):
        self.run([sys.executable, "scripts/stack/init-env.py", ENV])

    def setting(self, name):
        for line in (self.root / ENV).read_text().splitlines():
            if line.startswith(name + "="):
                return line.split("=", 1)[1]
        raise KeyError(name)

    def up(self):
        self.shape()
        self.run(self.compose("build", "--quiet", "compose-identity", "otel-collector"))
        self.run(self.compose("up", "--detach", "--no-build", "--wait", "--wait-timeout", "900"))
        self.run(["scripts/stack/wait-for-gateway.sh"])
        compose_probe.require_stack(self.project, ENV, (SHAPE,))

    def switch_on(self, service, *names):
        unknown = [name for name in names if name not in SWITCHES.get(service, ())]
        if unknown:
            raise SystemExit(f"rehearsal: FAILED: {service} did not start without {' and '.join(unknown)}, name it in SWITCHES")
        self.switches.setdefault(service, []).extend(names)
        self.shape()
        self.roll(service)

    def roll(self, *services):
        self.run(self.compose("up", "--detach", "--no-build", "--no-deps", "--force-recreate",
                              "--wait", "--wait-timeout", "300", *services))

    def instances(self, service):
        rows = [json.loads(line) for line in
                self.run(self.compose("ps", "--status", "running", "--format", "json", service)).splitlines()]
        names = sorted(row["Name"] for row in rows)
        if service in TWICE and len(names) != 2:
            raise SystemExit(f"rehearsal: FAILED: {service} runs {len(names)} instances, not two")
        return names

    def sql(self, database, statements, user="jaypay", fails=None):
        command = self.compose("exec", "--no-TTY", "postgres", "psql", "--no-psqlrc", "--quiet", "--tuples-only",
                               "--no-align", "--field-separator", SEPARATOR, "--set", "ON_ERROR_STOP=1",
                               "--username", user, "--dbname", database)
        try:
            out = self.run(command, statements)
        except Failed as failed:
            if fails is None or (fails is not True and fails not in failed.said):
                raise
            return None
        return [line.split(SEPARATOR) for line in out.splitlines() if line]

    def number(self, database, statement):
        return int(self.sql(database, statement)[0][0])

    def ask(self, url, instance=None, method="GET", headers=(), body=None):
        command = compose_probe.command(url, self.project, AUDIENCES, instance) + ["--config", "-"]
        config = [f'request = "{method}"', *(f'header = "{header}"' for header in headers)]
        if body is not None:
            config += ['header = "Content-Type: application/json"',
                       'data-binary = "' + json.dumps(body).replace("\\", "\\\\").replace('"', '\\"') + '"']
        out = self.run(command, "\n".join(config) + "\n")
        answer, _, status = out.rpartition("\n")
        try:
            return int(status), json.loads(answer or "null")
        except ValueError:
            return int(status), answer

    def last_lines(self, lines=40):
        try:
            said = self.run(self.compose("logs", "--no-color", "--tail", str(lines), *TWICE, "remittance-service"))
            known = [line.split("=", 1)[1] for line in (self.root / ENV).read_text().splitlines() if "=" in line]
        except (Failed, OSError) as failed:
            return f"the logs could not be read: {type(failed).__name__}"
        for value in sorted(filter(None, known), key=len, reverse=True):
            said = said.replace(value, "<redacted>")
        return said

    def remove(self):
        label = f"label={guard.LABEL}={self.project}"
        containers = self.run(["docker", "ps", "--all", "--quiet", "--filter", label]).split()
        if containers:
            rows = json.loads(self.run(["docker", "container", "inspect", *containers]))
            names = guard.ours([{"Name": row["Name"], "Labels": row["Config"]["Labels"]} for row in rows])
            self.run(["docker", "rm", "--force", "--volumes", *names])
        for network in self.run(["docker", "network", "ls", "--quiet", "--filter", label]).split():
            rows = json.loads(self.run(["docker", "network", "inspect", network]))
            for name in guard.ours(rows):
                self.run(["docker", "network", "rm", name])
        for volume in self.run(["docker", "volume", "ls", "--quiet", "--filter", label]).split():
            rows = json.loads(self.run(["docker", "volume", "inspect", volume]))
            for name in guard.ours(rows):
                self.run(["docker", "volume", "rm", name])
        for left in (ENV, SHAPE):
            (self.root / left).unlink(missing_ok=True)
