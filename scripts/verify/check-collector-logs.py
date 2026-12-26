#!/usr/bin/env python3
import calendar
import hashlib
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import time

import service_images

RUST_LINES = [
    '{"fields":{"management_port":9080,"port":8080},"level":"INFO","message":"money-aggregation-service started","target":"jaypay_common::server","timestamp":"2026-11-30T18:44:13.807709Z"}',
    '{"fields":{"error":"error sending request for url (http://127.0.0.1:1/memberships/address/Seocho): client error (Connect): tcp connect error: Connection refused (os error 111)"},"level":"WARN","message":"membership-service did not answer the members at an address","span_id":"ecfaaa60b665601c","target":"money_aggregation_service::adapter::membership","timestamp":"2026-11-30T18:44:13.886831Z","trace_id":"d095f583f7a463ba5422c0c48b54bcf5"}',
    '{"level":"ERROR","message":"a request for a money sum named no address","span_id":"a7d8491b173ed68b","target":"money_aggregation_service::adapter::web","timestamp":"2026-11-30T18:44:13.924863Z","trace_id":"dcd2e493bdf0f6e0c50164d7a2e07331"}',
    '{"level":"INFO","message":"money-aggregation-service stopped","target":"jaypay_common::server","timestamp":"2026-11-30T18:44:13.949299Z"}',
]
RUST_TIMES = ["2026-11-30T18:44:13.807792357Z", "2026-11-30T18:44:13.886963401Z", "2026-11-30T18:44:13.924986209Z", "2026-11-30T18:44:13.949382852Z"]
PANIC = ("thread 'tokio-runtime-worker' panicked at services/money-aggregation-service/src/main.rs:12:5:", "2026-11-30T18:44:14.000000001Z")
COMPONENT_LINES = [
    ("2026-11-30 18:44:15.120 UTC [1] LOG:  database system is ready to accept connections", "stderr", "2026-11-30T18:44:15.120000001Z"),
    ('{"@level":"info","@message":"core: vault is unsealed","@timestamp":"2026-11-30T18:44:15.200000Z"}', "stdout", "2026-11-30T18:44:15.200000001Z"),
    ('{"level":"info","ts":1796064255.3,"msg":"reconciled","target":"gateway"}', "stdout", "2026-11-30T18:44:15.300000001Z"),
]
VAULT_START_LINES = [(f"Unseal Key: {secrets.token_urlsafe(32)}", "stdout", "2026-11-30T18:44:15.400000001Z"),
                     (f"Root Token: {secrets.token_hex(16)}", "stdout", "2026-11-30T18:44:15.500000001Z")]
COMPONENT_LABEL = ("jaypay.logs", "component")
JOBS = "-jobs"
COLLECTOR = "otel-collector"
CLUSTER_COMPONENTS = [("platform", "postgres-0", "postgres"), ("platform", "keycloak-5b6c7d8e9f-k2k4z", "wait-for-postgres"),
                      ("envoy-gateway-system", "gateway-local-7c9d8e6f5-p2p4z", "envoy"),
                      ("local", "frontend-web-6d5f7c8b9-x2x4z", "frontend-web"),
                      ("dev", "frontend-web-6d5f7c8b9-abcde", "frontend-web"),
                      ("prod", "frontend-web-6d5f7c8b9-zyxwv", "frontend-web")]
CLUSTER_SKIPPED = [("platform", f"{COLLECTOR}-x2x4z", COLLECTOR), ("kube-system", "etcd-jaypay-control-plane", "etcd"),
                   ("argocd", "argocd-application-controller-0", "argocd-application-controller"),
                   ("envoy-gateway-system", "envoy-gateway-5f6d7c8b9-q2q4z", "envoy-gateway"),
                   ("local-path-storage", "local-path-provisioner-6d5f7c8b9-r2r4z", "local-path-provisioner")]
SEVERITY = {"TRACE": 1, "DEBUG": 5, "INFO": 9, "WARN": 13, "ERROR": 17}
FILE_ATTRIBUTES = {"log.iostream", "log.file.path", "logtag"}
COMPOSE_SERVICE_LABEL = "com.docker.compose.service"
OVERRIDE = {
    "exporters": {"file/check": {"path": "/out/records.json", "flush_interval": "100ms"}},
    "service": {"pipelines": {"logs": {"exporters": ["file/check"]}, "traces": {"exporters": ["file/check"]}}},
}
POD_NAMES = {"local": "6d5f7c8b9-x2x4z", "dev": "6d5f7c8b9-abcde", "prod": "6d5f7c8b9-zyxwv"}


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)


def nanos(stamp):
    seconds, _, rest = stamp.rstrip("Z").partition(".")
    return calendar.timegm(time.strptime(seconds, "%Y-%m-%dT%H:%M:%S")) * 10**9 + int(rest.ljust(9, "0")[:9])


def docker_line(text, stream, stamp, attrs):
    return json.dumps({"log": text + "\n", "stream": stream, **({"attrs": attrs} if attrs else {}), "time": stamp}) + "\n"


def cri_line(text, stream, stamp):
    return f"{stamp} {stream} F {text}\n"


CLUSTER_RUNTIMES = {"cluster with containerd": cri_line,
                    "cluster with Docker": lambda text, stream, stamp: docker_line(text, stream, stamp, {})}


def later(stamp, order):
    seconds, _, fraction = stamp.rstrip("Z").partition(".")
    return f"{seconds}.{int(fraction) + order:09d}Z"


def rust_lines(order=0):
    lines = [(line, "stdout", stamp) for line, stamp in zip(RUST_LINES, RUST_TIMES)] + [(PANIC[0], "stderr", PANIC[1])]
    return [(text, stream, later(stamp, order)) for text, stream, stamp in lines]


def plain(value):
    for kind in ("stringValue", "boolValue", "intValue"):
        if kind in value:
            return str(value[kind])
    number = value.get("doubleValue")
    return str(int(number)) if float(number).is_integer() else str(number)


def text_record(service, environment, text, stamp, kind):
    return {"service": service, "environment": environment, "kind": kind, "body": text, "level": "", "severity": 0,
            "time": nanos(stamp), "trace": "", "span": "", "scope": None, "fields": {}}


def component_lines(order=0):
    return [(text, stream, later(stamp, order)) for text, stream, stamp in COMPONENT_LINES]


def written_by_a_component(order=0):
    return component_lines(order) + [(text, stream, later(stamp, order)) for text, stream, stamp in VAULT_START_LINES]


def expected_of_component(service, environment, order=0):
    return [text_record(service, environment, text, stamp, COMPONENT_LABEL[1]) for text, _, stamp in component_lines(order)]


def expected(service, environment, order=0):
    records = []
    for text, _, stamp in rust_lines(order):
        if not text.startswith("{"):
            records.append(text_record(service, environment, text, stamp, None))
            continue
        line = json.loads(text)
        records.append({
            "service": service, "environment": environment, "kind": None, "body": line["message"], "level": line["level"],
            "severity": SEVERITY[line["level"]], "time": nanos(line["timestamp"]), "trace": line.get("trace_id", ""),
            "span": line.get("span_id", ""), "scope": line["target"],
            "fields": {key: str(value) for key, value in line.get("fields", {}).items()},
        })
    return records


def received(path):
    records = []
    if not os.path.exists(path):
        return records
    for batch in read(path).split("\n")[:-1]:
        for resource_logs in json.loads(batch).get("resourceLogs", []):
            resource = {item["key"]: plain(item["value"]) for item in resource_logs.get("resource", {}).get("attributes", [])}
            for scope_logs in resource_logs["scopeLogs"]:
                for record in scope_logs["logRecords"]:
                    attributes = {item["key"]: plain(item["value"]) for item in record.get("attributes", [])}
                    records.append({
                        "service": resource.get("service.name"), "environment": resource.get("deployment.environment.name"),
                        "kind": resource.get(COMPONENT_LABEL[0]),
                        "body": record.get("body", {}).get("stringValue", "").rstrip("\n"), "level": record.get("severityText", ""),
                        "severity": record.get("severityNumber", 0), "time": int(record.get("timeUnixNano", 0)),
                        "trace": record.get("traceId", ""), "span": record.get("spanId", ""), "scope": scope_logs.get("scope", {}).get("name"),
                        "fields": {key: value for key, value in attributes.items() if key not in FILE_ATTRIBUTES},
                    })
    return records


def matches(want, got):
    return all(got[key] == value for key, value in want.items() if not (key == "scope" and value is None))


def compose_inputs(work, root, built):
    label = re.search(r"^LABEL (\S+)=(\S+)$", read(os.path.join(root, "backend", "Dockerfile")), re.MULTILINE)
    if not label:
        sys.exit("check-collector-logs: FAILED: backend/Dockerfile sets no LABEL that marks the logs of a Rust service")
    result = subprocess.run(["docker", "compose", "config", "--no-interpolate", "--format", "json"],
                            cwd=os.path.join(root, "infra", "docker"), capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"check-collector-logs: FAILED: docker compose config: {result.stderr.strip()}")
    services = json.loads(result.stdout)["services"]
    built = built + sorted(name for name in services if name.endswith(JOBS) and name.removesuffix(JOBS) in built)
    for service in built:
        container_labels = {label.group(1): label.group(2), COMPOSE_SERVICE_LABEL: service}
        logged = (services[service].get("logging") or {}).get("options", {}).get("labels", "")
        attrs = {key: container_labels[key] for key in logged.split(",") if key in container_labels}
        container = hashlib.sha256(service.encode()).hexdigest()
        write(os.path.join(work, "docker", container, f"{container}-json.log"),
              "".join(docker_line(text, stream, stamp, attrs) for text, stream, stamp in rust_lines()))
    unlabelled = hashlib.sha256(b"a container of another project").hexdigest()
    write(os.path.join(work, "docker", unlabelled, f"{unlabelled}-json.log"),
          "".join(docker_line(text, stream, stamp, {}) for text, stream, stamp in rust_lines()))
    records = [record for service in built for record in expected(service, "compose")]
    for service in sorted(set(services) - set(built)):
        container_labels = {**(services[service].get("labels") or {}), COMPOSE_SERVICE_LABEL: service}
        marked = container_labels.get(COMPONENT_LABEL[0]) == COMPONENT_LABEL[1]
        if marked == (service == COLLECTOR):
            sys.exit(f"check-collector-logs: FAILED: compose.yaml: {service} must {'not ' if marked else ''}have the label "
                     f"{'='.join(COMPONENT_LABEL)}. Every container but the Collector and the services has it")
        logged = (services[service].get("logging") or {}).get("options", {}).get("labels", "")
        attrs = {key: container_labels[key] for key in logged.split(",") if key in container_labels}
        container = hashlib.sha256(service.encode()).hexdigest()
        write(os.path.join(work, "docker", container, f"{container}-json.log"),
              "".join(docker_line(text, stream, stamp, attrs) for text, stream, stamp in written_by_a_component()))
        if marked:
            records += expected_of_component(service, "compose")
    return records


def cluster_inputs(work, built, runtime_line, scope):
    records = []
    for number, service in enumerate(built):
        for place, (environment, pod) in enumerate(POD_NAMES.items()):
            order = number + place * len(built)
            directory = os.path.join(work, "pods", f"{environment}_{service}-{pod}_00000000-0000-4000-8000-{order:012d}", service)
            write(os.path.join(directory, "0.log"), "".join(runtime_line(text, stream, stamp) for text, stream, stamp in rust_lines(order)))
            if environment == scope:
                records += expected(service, environment, order)
    for number, (namespace, pod, container) in enumerate(CLUSTER_COMPONENTS + CLUSTER_SKIPPED):
        directory = os.path.join(work, "pods", f"{namespace}_{pod}_00000000-0000-4000-9000-{number:012d}", container)
        write(os.path.join(directory, "0.log"), "".join(runtime_line(text, stream, stamp) for text, stream, stamp in written_by_a_component(number)))
        if namespace in (scope, "platform", "envoy-gateway-system") and (namespace, pod, container) in CLUSTER_COMPONENTS:
            records += expected_of_component(container, namespace, number)
    return records


def cluster_config(rendered_dir, scope):
    platform = "platform" if scope == "local" else f"platform-{scope}"
    for line in read(os.path.join(rendered_dir, "config", platform + ".json")).splitlines():
        entry = json.loads(line)
        if entry["configMap"] == "otel-collector-files" and entry["key"] == "config.yaml":
            return json.dumps(entry["content"])
    sys.exit("check-collector-logs: FAILED: the rendered platform has no config.yaml in the ConfigMap otel-collector-files")


def collect(work, image, config, want):
    write(os.path.join(work, "config.yaml"), config)
    write(os.path.join(work, "check.yaml"), json.dumps(OVERRIDE))
    os.makedirs(os.path.join(work, "out"))
    name = f"check-collector-logs-{secrets.token_hex(4)}"
    mounts = [("config.yaml", "/etc/otelcol-contrib/config.yaml"), ("check.yaml", "/etc/otelcol-contrib/check.yaml"),
              ("docker", "/var/lib/docker/containers"), ("pods", "/var/log/pods")]
    command = ["docker", "run", "--detach", "--name", name, "--network", "none", "--user", f"{os.getuid()}:{os.getgid()}",
               "--read-only", "--tmpfs", "/var/lib/otelcol", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
               "--env", "CLICKHOUSE_PASSWORD", "--volume", f"{os.path.join(work, 'out')}:/out"]
    for directory in ("docker", "pods"):
        os.makedirs(os.path.join(work, directory), exist_ok=True)
    for source, target in mounts:
        command += ["--volume", f"{os.path.join(work, source)}:{target}:ro"]
    command += [image, "--config", "/etc/otelcol-contrib/config.yaml", "--config", "/etc/otelcol-contrib/check.yaml"]
    started = subprocess.run(command, capture_output=True, text=True, env={**os.environ, "CLICKHOUSE_PASSWORD": secrets.token_hex(16)})
    if started.returncode != 0:
        sys.exit(f"check-collector-logs: FAILED: the Collector did not start: {started.stderr.strip()}")
    try:
        deadline = time.monotonic() + 60
        while len(received(os.path.join(work, "out", "records.json"))) < len(want) and time.monotonic() < deadline:
            time.sleep(0.5)
        time.sleep(1)
        subprocess.run(["docker", "stop", "--time", "10", name], capture_output=True)
        output = subprocess.run(["docker", "logs", name], capture_output=True, text=True)
        return received(os.path.join(work, "out", "records.json")), output.stdout + output.stderr
    finally:
        subprocess.run(["docker", "rm", "--force", name], capture_output=True)


def judge(stack, want, got, collector_log, built):
    problems = [f"{stack}: the Collector logged {line.strip()}" for line in collector_log.splitlines() if re.search(r"\t(warn|error)\t", line)]
    unmatched = list(got)
    for record in want:
        found = next((candidate for candidate in unmatched if matches(record, candidate)), None)
        if found is None:
            problems.append(f"{stack}: no log record {json.dumps(record)}")
        else:
            unmatched.remove(found)
    for record in unmatched:
        problems.append(f"{stack}: an unexpected log record {json.dumps(record)}")
    if not problems:
        print(f"check-collector-logs: {stack}: {len(got)} log records of {', '.join(built)} with the service, environment, level, time, "
              "scope, trace and span ids of each line, and of the other containers as text, the Collector left out")
    return problems


def main():
    root, rendered_dir = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    image = re.findall(r"^FROM\s+(\S+)", read(os.path.join(root, "infra", "docker", "otel-collector", "Dockerfile")), re.MULTILINE)[-1]
    built = service_images.built(root)
    base = os.path.join(root, "build", "collector-logs")
    shutil.rmtree(base, ignore_errors=True)
    problems = []
    cases = [(f"{name} in {scope}", runtime, scope) for name, runtime in CLUSTER_RUNTIMES.items() for scope in POD_NAMES]
    for stack, runtime_line, scope in [("compose", None, None)] + cases:
        work = os.path.join(base, stack)
        os.makedirs(work)
        if runtime_line is None:
            want = compose_inputs(work, root, built)
            config = read(os.path.join(root, "infra", "docker", "otel-collector", "config.yaml"))
        else:
            want = cluster_inputs(work, built, runtime_line, scope)
            config = cluster_config(rendered_dir, scope)
        got, collector_log = collect(work, image, config, want)
        problems += judge(stack, want, got, collector_log, built)
    for problem in problems:
        print(f"check-collector-logs: {problem}")
    if problems:
        sys.exit(f"check-collector-logs: FAILED: {len(problems)} problem(s)")
    shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
