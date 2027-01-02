import contextlib
import json
import os
import re
import subprocess
import threading
import urllib.error
import urllib.parse
import urllib.request

import samples as taken
import traffic as base

PROFILE = "jaypay"
CONTEXT = f"kind-{PROFILE}"
LOOPBACK = ("127.0.0.1", "localhost", "::1")
POSTGRES = "postgres-0"
GATEWAYS = "envoy-gateway-system"
SITES = ("web", "admin", "settlement")
SAMPLE_SECONDS = 3
CONNECTION_SECONDS = 1
FORWARD_SECONDS = 30
CONNECTIONS = (
    "SELECT 'tick', 0, 0 "
    "UNION ALL "
    "SELECT host(client_addr), count(*) FILTER (WHERE state <> 'idle'), count(*) "
    "FROM pg_stat_activity WHERE backend_type = 'client backend' AND client_addr IS NOT NULL GROUP BY 1"
)
GIVEN = ("PATH", "HOME", "TMPDIR")
UNITS = {"": 1, "n": 1e-9, "u": 1e-6, "m": 1e-3, "k": 1e3, "M": 1e6, "G": 1e9, "T": 1e12, "Ki": 2**10, "Mi": 2**20, "Gi": 2**30, "Ti": 2**40}
FORWARDED = re.compile(r"^Forwarding from 127\.0\.0\.1:(\d+) ")


def setting(root, environment, name):
    with open(os.path.join(root, "deploy/envs", environment, "gitops.yaml")) as file:
        for line in file:
            found = re.match(rf"^{name}: *(.+)$", line.rstrip("\n"))
            if found:
                return found.group(1)
    raise base.ConfigError(f"deploy/envs/{environment}/gitops.yaml names no {name}")


def surroundings():
    return {name: os.environ[name] for name in GIVEN if name in os.environ}


def on_this_machine(server):
    return urllib.parse.urlparse(server).hostname in LOOPBACK


def quantity(text):
    found = re.match(r"^([0-9.]+)([a-zA-Z]*)$", str(text))
    if not found or found.group(2) not in UNITS:
        raise ValueError(f"{text} is no quantity")
    return float(found.group(1)) * UNITS[found.group(2)]


def used(summary, namespace):
    found = {}
    for pod in summary.get("pods", []):
        named = pod.get("podRef", {})
        if named.get("namespace") != namespace:
            continue
        found[named["name"]] = {"cpu": pod.get("cpu", {}).get("usageNanoCores", 0) / 1e7, "memoryBytes": pod.get("memory", {}).get("workingSetBytes", 0)}
    return found


def limit(containers, name):
    stated = [container.get("resources", {}).get("limits", {}).get(name) for container in containers]
    return sum(quantity(value) for value in stated) if stated and all(stated) else None


def stated(pods):
    found = {}
    for pod in pods.get("items", []):
        statuses = pod.get("status", {}).get("containerStatuses", [])
        containers = pod.get("spec", {}).get("containers", [])
        found[pod["metadata"]["name"]] = {
            "address": pod.get("status", {}).get("podIP", "") if pod.get("status", {}).get("phase") == "Running" else "",
            "restarts": sum(status.get("restartCount", 0) for status in statuses),
            "oomKilled": any(status.get("lastState", {}).get("terminated", {}).get("reason") == "OOMKilled" for status in statuses),
            "cores": limit(containers, "cpu"),
            "memoryLimit": limit(containers, "memory"),
        }
    return found


def capacity(nodes):
    found = [node.get("status", {}).get("capacity", {}) for node in nodes.get("items", [])]
    return sum(quantity(node.get("cpu", "0")) for node in found), sum(quantity(node.get("memory", "0")) for node in found)


def containers(highest, before, after, node_cores):
    found = {}
    for name in {**highest, **after}:
        pod = after.get(name) or before.get(name) or {}
        restarts = pod.get("restarts", 0) - before.get(name, {}).get("restarts", 0)
        if name not in highest and restarts <= 0:
            continue
        most = highest.get(name, {"cpu": 0.0, "memoryBytes": 0})
        memory = pod.get("memoryLimit")
        found[name] = {
            "cpu": round(most["cpu"], 1),
            "cores": pod.get("cores") or node_cores,
            "memory": round(100 * most["memoryBytes"] / memory, 1) if memory else 0.0,
            "killed": restarts > 0,
            "memoryBytes": most["memoryBytes"],
            "restarts": restarts,
            "oomKilled": restarts > 0 and pod.get("oomKilled", False),
        }
    return found


def connection_samples(lines, begun):
    found = []
    for at, line in lines:
        fields = line.split("\t")
        if len(fields) != 3 or not fields[1].isdigit() or not fields[2].isdigit():
            continue
        if fields[0] == "tick":
            found.append({"at": round(at - begun, 2), "rows": {}})
        elif found:
            found[-1]["rows"][fields[0]] = {"busy": int(fields[1]), "open": int(fields[2])}
    return found


def connections(kept, names):
    by_address = {}
    for sample in kept:
        for address, counted in sample["rows"].items():
            most = by_address.setdefault(names.get(address, address), {"busy": 0, "open": 0})
            most["busy"] = max(most["busy"], counted["busy"])
            most["open"] = max(most["open"], counted["open"])
    return {
        "samples": len(kept),
        "busy": max((sum(counted["busy"] for counted in sample["rows"].values()) for sample in kept), default=0),
        "open": max((sum(counted["open"] for counted in sample["rows"].values()) for sample in kept), default=0),
        "byAddress": dict(sorted(by_address.items())),
    }


class Forward:
    def __init__(self, command):
        self.port = None
        self.said = ""
        self.found = threading.Event()
        self.process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1, env=surroundings())
        self.thread = threading.Thread(target=self.read, daemon=True)
        self.thread.start()

    def read(self):
        for line in self.process.stdout:
            self.said = line.strip() or self.said
            listening = FORWARDED.match(line)
            if listening and self.port is None:
                self.port = int(listening.group(1))
                self.found.set()
        self.found.set()

    def stop(self):
        self.process.kill()
        self.process.wait(timeout=10)


class Watch:
    def __init__(self, cluster):
        self.cluster = cluster
        nodes = cluster.read("get", "nodes")
        self.node_cores, _ = capacity(nodes)
        self.nodes = [node["metadata"]["name"] for node in nodes.get("items", [])]
        self.before = stated(cluster.pods())
        self.after = self.before
        self.highest = {}
        self.read = 0
        self.failed = 0
        self.ids = {}
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.activity = cluster.stream(f"{taken.ACTIVITY} \\watch {taken.SAMPLE_INTERVAL}\n")
        self.addresses = cluster.stream(f"{CONNECTIONS} \\watch {CONNECTION_SECONDS}\n")

    @property
    def activity_lines(self):
        return self.activity.lines

    @property
    def machine_lines(self):
        return []

    def sample(self):
        for node in self.nodes:
            summary = json.loads(self.cluster.kubectl("get", "--raw", f"/api/v1/nodes/{node}/proxy/stats/summary"))
            for name, now in used(summary, self.cluster.namespace).items():
                most = self.highest.setdefault(name, {"cpu": 0.0, "memoryBytes": 0})
                most["cpu"] = max(most["cpu"], now["cpu"])
                most["memoryBytes"] = max(most["memoryBytes"], now["memoryBytes"])

    def watch(self):
        while not self.stopped.is_set():
            try:
                self.sample()
                self.read += 1
            except (base.ConfigError, ValueError, KeyError):
                self.failed += 1
            self.stopped.wait(SAMPLE_SECONDS)

    def __enter__(self):
        with contextlib.ExitStack() as entered:
            entered.enter_context(self.activity)
            entered.enter_context(self.addresses)
            self.entered = entered.pop_all()
        self.thread.start()
        return self

    def __exit__(self, *raised):
        self.stopped.set()
        self.thread.join(timeout=30)
        return self.entered.__exit__(*raised)

    def containers(self):
        self.after = stated(self.cluster.pods())
        return containers(self.highest, self.before, self.after, self.node_cores)

    def also(self, begun, duration):
        names = {pod["address"]: name for pods in (self.before, self.after) for name, pod in pods.items() if pod["address"]}
        kept = [sample for sample in connection_samples(self.addresses.lines, begun) if 0 <= sample["at"] <= duration]
        return {"connections": connections(kept, names), "podSamples": {"read": self.read, "failed": self.failed}}


class Cluster:
    def __init__(self, root, args, run=None):
        self.args = args
        self.kubeconfig = os.path.join(root, "build/k8s/kubeconfig")
        self.namespace = setting(root, "local", "namespace")
        self.platform = setting(root, "platform", "namespace")
        self.run = run or subprocess.run
        self.forwards = []
        self.money = None

    def command(self, *words):
        return ["kubectl", "--kubeconfig", self.kubeconfig, "--context", CONTEXT, *words]

    def kubectl(self, *words):
        out = self.run(self.command(*words), capture_output=True, text=True, check=False, env=surroundings())
        if out.returncode != 0:
            raise base.ConfigError(f"kubectl {' '.join(word for word in words[:4] if not word.startswith('--'))} failed: {out.stderr.strip()[:200]}")
        return out.stdout

    def stream(self, given):
        return taken.watched_statement(self.command("--namespace", self.namespace, "exec", "-i", POSTGRES, "--"), given, env=surroundings())

    def read(self, *words):
        return json.loads(self.kubectl(*words, "--output", "json"))

    def pods(self):
        return self.read("--namespace", self.namespace, "get", "pods")

    def forward(self, namespace, target, ports):
        forward = Forward(self.command("--namespace", namespace, "port-forward", target, ports))
        self.forwards.append(forward)
        forward.found.wait(FORWARD_SECONDS)
        if forward.port is None:
            raise base.ConfigError(f"the port-forward to {target} of {namespace} did not start: {forward.said[:200]}")
        return forward.port

    def confirm(self):
        out = self.run(self.command("config", "view", "--minify", "--output", "jsonpath={.clusters[0].cluster.server}"), capture_output=True, text=True, check=False, env=surroundings())
        server = out.stdout.strip()
        if out.returncode != 0 or not server:
            raise base.ConfigError(f"{self.kubeconfig} has no context {CONTEXT}, which make k8s-up writes, so no load is started")
        if not on_this_machine(server):
            raise base.ConfigError(f"the context {CONTEXT} is the cluster at {server}, which is not on this machine, so no load is started")

    def __enter__(self):
        self.confirm()
        try:
            self.open()
        except BaseException:
            self.__exit__()
            raise
        return self

    def open(self):
        args = self.args
        selector = f"gateway.envoyproxy.io/owning-gateway-namespace={self.namespace},gateway.envoyproxy.io/owning-gateway-name=gateway"
        gateway = self.kubectl("--namespace", GATEWAYS, "get", "service", "--output", "name", "--selector", selector).split()
        if not gateway:
            raise base.ConfigError(f"no service of the gateway of {self.namespace} in {GATEWAYS}")
        for site in SITES:
            port = self.kubectl("--namespace", self.namespace, "get", "gateway", "gateway", "--output", f'jsonpath={{.spec.listeners[?(@.name=="{site}")].port}}').strip()
            if not port.isdigit():
                raise base.ConfigError(f"the gateway of {self.namespace} has no listener {site}")
            self.forward(GATEWAYS, gateway[0], f"{port}:{port}")
            setattr(args, site, f"http://localhost:{port}")
        args.prometheus = f"http://127.0.0.1:{self.forward(self.platform, 'service/prometheus', ':9090')}"
        self.money = f"http://127.0.0.1:{self.forward(self.namespace, 'service/money-service', ':8080')}"

    def __exit__(self, *_):
        for forward in self.forwards:
            forward.stop()

    def rows(self, database, sql):
        out = self.run(self.command("--namespace", self.namespace, "exec", POSTGRES, "--", "psql", "-U", "jaypay", "-d", database, "-tA", "-F", "\t", "-c", sql), capture_output=True, text=True, check=False, env=surroundings())
        if out.returncode != 0:
            raise base.ConfigError(f"psql on {database} failed: {out.stderr.strip()[:200]}")
        return [line.split("\t") for line in out.stdout.splitlines() if line]

    def watch(self):
        return Watch(self)

    def capacity(self):
        cores, memory = capacity(self.read("get", "nodes"))
        return f"{cores:g} CPUs and {memory:.0f} bytes for the nodes of {CONTEXT}"

    def ledger(self, traffic):
        accounts = self.kubectl("--namespace", GATEWAYS, "get", "serviceaccounts", "--output", "name").split()
        gateways = [name.partition("/")[2] for name in accounts if re.match(rf"^serviceaccount/envoy-{re.escape(self.namespace)}-gateway-[a-z0-9]*$", name)]
        if not gateways:
            return 0, f"no service account of the gateway of {self.namespace} in {GATEWAYS}"
        request = urllib.request.Request(f"{self.money}/ledger/reconciliation?freshness=strict")
        request.add_header("Accept", "application/json")
        request.add_header("X-JayPay-Service", "gateway")
        request.add_header("X-JayPay-Service-Token", self.kubectl("--namespace", GATEWAYS, "create", "token", gateways[0], "--audience", "money-service", "--duration", "10m").strip())
        try:
            with urllib.request.urlopen(request, timeout=60) as reply:
                return reply.status, base.parse(reply.read())
        except urllib.error.HTTPError as error:
            return error.code, base.parse(error.read())
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            return 0, str(error)
