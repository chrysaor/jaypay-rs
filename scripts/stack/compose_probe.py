import json
import os
import re
import socket
import subprocess
import sys

CURL_IMAGE = "curlimages/curl:8.23.0@sha256:3fb7e13e5d179a845c97d78204f3f1064d1907037f26a3ebf91710571151fd93"


PROJECT = "jaypay"
GATEWAY = "gateway"
AUDIENCES = ("banking-service", "money-service", "wallet-service")
PORTS = {
    "gateway": {port: port for port in (8090, 8091, 8094, 8097, 8098, 8099)},
    "keycloak": {8092: 8080},
    "grafana": {3030: 3000},
    "clickhouse": {8123: 8123},
    "vault": {8200: 8200},
    "prometheus": {9090: 9090},
}


def default_project():
    return os.environ.get("COMPOSE_PROJECT_NAME") or PROJECT


def container(project=None):
    project = project or default_project()
    return ["docker", "run", "--rm", "-i", "--network", f"{project}_default",
            "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges"]


def check_ports(rows, project=PROJECT):
    bindings = {(row["Service"], port["PublishedPort"], port["TargetPort"])
                for row in rows for port in row.get("Publishers") or []
                if port["URL"] == "127.0.0.1" and port["Protocol"] == "tcp"}
    for name, ports in PORTS.items():
        if any((name, host, target) not in bindings for host, target in ports.items()):
            raise SystemExit(f"Expected the local ports of {name} in {project}")


def require_stack(project=None, env_file=None, overlays=()):
    project = project or default_project()
    endpoint = os.environ.get("DOCKER_HOST")
    if not endpoint or os.environ.get("DOCKER_CONTEXT"):
        endpoint = subprocess.check_output(["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], text=True).strip()
    if not endpoint.startswith("unix://"):
        raise SystemExit("A direct call to a service needs a local Docker socket")
    compose = ["docker", "compose", "-p", project, *(("--env-file", env_file) if env_file else ()), "-f", "infra/docker/compose.yaml"]
    for overlay in overlays:
        compose.extend(["-f", overlay])
    running = subprocess.check_output([*compose, "ps", "--status", "running", "--format", "json"], text=True)
    rows = [json.loads(line) for line in running.splitlines()]
    check_ports(rows, project)
    if socket.has_ipv6:
        for ports in PORTS.values():
            for port in ports:
                with socket.socket(socket.AF_INET6) as client:
                    client.settimeout(1)
                    if client.connect_ex(("::1", port)) == 0:
                        raise SystemExit(f"Another listener owns IPv6 localhost port {port}")
    names = {row["Service"] for row in rows}
    if not {"compose-identity", "postgres", "money-service", "banking-service", "wallet-service"} <= names:
        raise SystemExit(f"Start the complete {project} project first")
    ids = [row["ID"] for row in rows if row["Service"].removesuffix("-jobs").endswith("-service")]
    proof = '{{range .Config.Env}}{{if eq . "SERVICE_IDENTITY=proven"}}yes{{end}}{{end}}'
    modes = subprocess.check_output(["docker", "inspect", "--format", proof, *ids], text=True)
    if modes.splitlines() != ["yes"] * len(ids):
        raise SystemExit("Every service and job must verify its callers")
    os.environ.update(no_proxy="*", NO_PROXY="*")
    require_refusal(project)


def require_refusal(project=None):
    status = subprocess.check_output(
        [*container(project), CURL_IMAGE, "--noproxy", "*", "-sS", "--max-time", "10", "-o", "/dev/null", "-w", "%{http_code}",
         "-H", "X-JayPay-Service: gateway", "http://money-service:8080/ledger/reconciliation"],
        stdin=subprocess.DEVNULL, text=True)
    if status != "401":
        raise SystemExit("Expected HTTP 401 for a gateway name without a token")


def command(url, project=None, audiences=AUDIENCES, instance=None, name=GATEWAY, proof=True):
    project = project or default_project()
    target = re.fullmatch(r"http://([a-z0-9-]+-service):8080/[^\s]*", url)
    if not target:
        raise ValueError("expected a Compose service URL")
    service = target[1]
    docker = container(project)
    curl = [CURL_IMAGE, "--noproxy", "*", "-sS", "--globoff", "--path-as-is", "--max-time", "90", "-w", "\n%{http_code}"]
    if instance is not None:
        if not re.fullmatch(re.escape(f"{project}-{service}-") + "[0-9]+", instance):
            raise ValueError("expected an instance of the service in the project")
        curl.extend(["--connect-to", f"{service}:8080:{instance}:8080"])
    if proof and service in audiences:
        docker.extend(["--mount", f"type=volume,src={project}_identity-gateway,dst=/run/proof,"
                       f"volume-subpath=service-tokens/{service},readonly"])
        curl.extend(["--variable", "proof@/run/proof", "--expand-header", "X-JayPay-Service-Token: {{proof}}",
                     "-H", f"X-JayPay-Service: {name}"])
    return docker + curl + ["--url", url]


def arguments(words):
    match words:
        case [url] if not url.startswith("--"):
            return command(url)
        case ["--unproven", url]:
            return command(url, proof=False)
        case ["--named", name, url] if re.fullmatch(r"[a-z0-9-]+", name):
            return command(url, name=name)
    raise SystemExit("usage: compose_probe.py --check | [--unproven | --named <service>] <url of a service>")


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        require_stack()
    else:
        os.execvp("docker", arguments(sys.argv[1:]) + ["--config", "-"])
