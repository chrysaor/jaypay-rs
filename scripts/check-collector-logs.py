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
JAVA_LINE = ('{"@timestamp":"2026-11-30T18:34:29.775797290Z","log":{"level":"INFO","logger":"com.jaypay.membership.adapter.in.axon.CheckMembershipHandler"},'
             '"process":{"pid":1,"thread":{"name":"CommandProcessor-0"}},"service":{"name":"membership-service","version":"0.9.0"},'
             '"message":"Member 1352 of recharge smoke-saga-1796063667 is valid","traceId":"752ae6a30545770c5c1e688187f130b0","spanId":"497e407bb74e93cf","ecs":{"version":"8.11"}}')
JAVA_TIME = "2026-11-30T18:34:29.776200396Z"
SEVERITY = {"TRACE": 1, "DEBUG": 5, "INFO": 9, "WARN": 13, "ERROR": 17}
FILE_ATTRIBUTES = {"log.iostream", "log.file.path", "logtag"}
COMPOSE_SERVICE_LABEL = "com.docker.compose.service"
OVERRIDE = {
    "exporters": {"file/check": {"path": "/out/records.json", "flush_interval": "100ms"}},
    "service": {"pipelines": {"logs": {"exporters": ["file/check"]}, "traces": {"exporters": ["file/check"]}}},
}
POD_NAMES = {"development": "6d5f7c8b9-x2x4z", "staging": "6d5f7c8b9-abcde"}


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


def expected(service, environment, order=0):
    records = []
    for text, _, stamp in rust_lines(order):
        if not text.startswith("{"):
            records.append({"service": service, "environment": environment, "body": text, "level": "", "severity": 0,
                            "time": nanos(stamp), "trace": "", "span": "", "scope": None, "fields": {}})
            continue
        line = json.loads(text)
        records.append({
            "service": service, "environment": environment, "body": line["message"], "level": line["level"],
            "severity": SEVERITY[line["level"]], "time": nanos(line["timestamp"]), "trace": line.get("trace_id", ""),
            "span": line.get("span_id", ""), "scope": line["target"],
            "fields": {key: str(value) for key, value in line.get("fields", {}).items()},
        })
    return records


def received(path):
    records = []
    if not os.path.exists(path):
        return records
    for batch in read(path).splitlines():
        for resource_logs in json.loads(batch).get("resourceLogs", []):
            resource = {item["key"]: plain(item["value"]) for item in resource_logs.get("resource", {}).get("attributes", [])}
            for scope_logs in resource_logs["scopeLogs"]:
                for record in scope_logs["logRecords"]:
                    attributes = {item["key"]: plain(item["value"]) for item in record.get("attributes", [])}
                    records.append({
                        "service": resource.get("service.name"), "environment": resource.get("deployment.environment.name"),
                        "body": record.get("body", {}).get("stringValue", "").rstrip("\n"), "level": record.get("severityText", ""),
                        "severity": record.get("severityNumber", 0), "time": int(record.get("timeUnixNano", 0)),
                        "trace": record.get("traceId", ""), "span": record.get("spanId", ""), "scope": scope_logs.get("scope", {}).get("name"),
                        "fields": {key: value for key, value in attributes.items() if key not in FILE_ATTRIBUTES},
                    })
    return records


def matches(want, got):
    return all(got[key] == value for key, value in want.items() if not (key == "scope" and value is None))


def compose_inputs(work, root, built, pulled):
    label = re.search(r"^LABEL (\S+)=(\S+)$", read(os.path.join(root, "backend", "Dockerfile")), re.MULTILINE)
    if not label:
        sys.exit("check-collector-logs: FAILED: backend/Dockerfile sets no LABEL that marks the logs of a Rust service")
    result = subprocess.run(["docker", "compose", "config", "--no-interpolate", "--format", "json"],
                            cwd=os.path.join(root, "infra", "docker"), capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"check-collector-logs: FAILED: docker compose config: {result.stderr.strip()}")
    services = json.loads(result.stdout)["services"]
    for service in built + pulled:
        image_labels = {label.group(1): label.group(2)} if service in built else {}
        container_labels = {**image_labels, COMPOSE_SERVICE_LABEL: service}
        logged = (services[service].get("logging") or {}).get("options", {}).get("labels", "")
        attrs = {key: container_labels[key] for key in logged.split(",") if key in container_labels}
        lines = rust_lines() if service in built else [(JAVA_LINE, "stdout", JAVA_TIME)]
        container = hashlib.sha256(service.encode()).hexdigest()
        write(os.path.join(work, "docker", container, f"{container}-json.log"),
              "".join(docker_line(text, stream, stamp, attrs) for text, stream, stamp in lines))
    return [record for service in built for record in expected(service, "compose")]


def cluster_inputs(work, built, pulled):
    records = []
    for number, service in enumerate(built + pulled):
        for environment, pod in POD_NAMES.items():
            directory = os.path.join(work, "pods", f"{environment}_{service}-{pod}_00000000-0000-4000-8000-{number:06d}{len(environment):06d}", service)
            if service in pulled:
                write(os.path.join(directory, "0.log"), docker_line(JAVA_LINE, "stdout", JAVA_TIME, {}))
            elif environment == "staging":
                write(os.path.join(directory, "0.log"), "".join(docker_line(text, stream, stamp, {}) for text, stream, stamp in rust_lines(number)))
            else:
                write(os.path.join(directory, "0.log"), "".join(cri_line(text, stream, stamp) for text, stream, stamp in rust_lines(number)))
            if service in built:
                records += expected(service, environment, number)
    return records


def cluster_config(rendered_dir):
    for line in read(os.path.join(rendered_dir, "config", "platform.json")).splitlines():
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


def judge(stack, want, got, collector_log, built, pulled):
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
    stored_twice = sorted({record["service"] for record in got if record["service"] in pulled})
    if stored_twice:
        problems.append(f"{stack}: the Collector read the stdout of {', '.join(stored_twice)}, which send their logs over OTLP")
    if not problems:
        print(f"check-collector-logs: {stack}: {len(got)} log records of {', '.join(built)} with the service, environment, level, time, "
              f"scope, trace and span ids of each line, and none of {len(pulled)} services that send their logs over OTLP")
    return problems


def main():
    root, rendered_dir = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    image = re.findall(r"^FROM\s+(\S+)", read(os.path.join(root, "infra", "docker", "otel-collector", "Dockerfile")), re.MULTILINE)[-1]
    built, pulled = service_images.built(root), service_images.pulled(root)
    base = os.path.join(root, "build", "collector-logs")
    shutil.rmtree(base, ignore_errors=True)
    problems = []
    for stack in ("compose", "cluster"):
        work = os.path.join(base, stack)
        os.makedirs(work)
        if stack == "compose":
            want = compose_inputs(work, root, built, pulled)
            config = read(os.path.join(root, "infra", "docker", "otel-collector", "config.yaml"))
        else:
            want = cluster_inputs(work, built, pulled)
            config = cluster_config(rendered_dir)
        got, collector_log = collect(work, image, config, want)
        problems += judge(stack, want, got, collector_log, built, pulled)
    for problem in problems:
        print(f"check-collector-logs: {problem}")
    if problems:
        sys.exit(f"check-collector-logs: FAILED: {len(problems)} problem(s)")
    shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
