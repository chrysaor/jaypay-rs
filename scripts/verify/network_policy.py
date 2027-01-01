import json
import re

from workload import WITH_PODS, pod_template

GATEWAY = "the gateway"
GATEWAY_POD_LABEL = "gateway.envoyproxy.io/owning-gateway-name"
NAME = "app.kubernetes.io/name"
NAMESPACE_LABEL = "kubernetes.io/metadata.name"
MANAGEMENT_PORT = "management"
SCRAPER = "prometheus"
ADDRESS = re.compile(r"(^|//|[@,=\s\"'])([a-z0-9][a-z0-9-]*)((?:\.[a-z0-9-]+)*)(?::(\d+))?(?=$|[/?,;\s\"'])")


def load(path):
    with open(path, encoding="utf-8") as handle:
        return [json.loads(line) for line in handle if line.strip()]


def services(manifests):
    result = {}
    for manifest in manifests:
        if manifest.get("kind") == "Service":
            ports = {}
            for port in manifest["spec"].get("ports", []):
                if port.get("protocol", "TCP") != "TCP":
                    continue
                target = port.get("targetPort", port["port"])
                ports[port["port"]] = target
                if "name" in port:
                    ports[port["name"]] = target
            result[manifest["metadata"]["name"]] = {"selector": manifest["spec"].get("selector", {}), "ports": ports}
    return result


def matches_port(port, container):
    target = port.get("targetPort", port["port"])
    return (port["port"] == container["containerPort"]
            and port.get("protocol", "TCP") == container.get("protocol", "TCP")
            and port.get("name") == container.get("name")
            and target == (container.get("name") if isinstance(target, str) else container["containerPort"]))


def service_port_problems(manifests, namespace):
    problems = []
    workloads = [(item, pod_template(item)) for item in manifests if item.get("kind") in WITH_PODS]
    for service in manifests:
        if service.get("kind") != "Service" or not service["spec"].get("selector"):
            continue
        name = service["metadata"]["name"]
        scope = service["metadata"].get("namespace", namespace)
        selector = service["spec"]["selector"]
        selected = [(item, pod) for item, pod in workloads
                    if item["metadata"].get("namespace", namespace) == scope
                    and selector.items() <= pod["metadata"].get("labels", {}).items()]
        if not selected:
            problems.append(f"Service {name} selects no workload in {scope}")
        for item, pod in selected:
            ports = [port for container in pod["spec"]["containers"] for port in container.get("ports") or []]
            for port in service["spec"].get("ports", []):
                if not any(matches_port(port, declared) for declared in ports):
                    problems.append(f"Service {name} port {port['port']} does not match a container port of {item['kind']} {item['metadata']['name']}")
    return problems


def config_strings(node):
    if isinstance(node, dict):
        if isinstance(node.get("host"), str) and isinstance(node.get("port"), (int, str)):
            yield f"{node['host']}:{node['port']}"
        for value in node.values():
            yield from config_strings(value)
    elif isinstance(node, list):
        for value in node:
            yield from config_strings(value)
    elif isinstance(node, str):
        yield node


def targets(text, known, namespace, bare):
    for prefix, host, suffix, port in ADDRESS.findall(text):
        target_namespace = suffix.split(".")[1] if suffix else namespace
        if (target_namespace, host) not in known:
            continue
        if suffix and suffix not in (f".{target_namespace}", f".{target_namespace}.svc", f".{target_namespace}.svc.cluster.local"):
            continue
        if port:
            yield target_namespace, host, int(port)
        elif bare or prefix == "//":
            yield target_namespace, host, None


def caller_label(caller_namespace, caller, namespace):
    return caller if caller == GATEWAY or caller_namespace == namespace else f"{caller_namespace}/{caller}"


def known_services(envs):
    return {(namespace, name): service for namespace, manifests, _ in envs for name, service in services(manifests).items()}


def derived_calls(envs):
    known = known_services(envs)
    edges, problems = set(), []

    def add(caller_namespace, caller, callee_namespace, callee, port, source):
        ports = known[(callee_namespace, callee)]["ports"]
        if port is None and not ports:
            problems.append(f"{caller}: {source} points at {callee}, a Service without a TCP port")
        elif port is None:
            edges.update((callee_namespace, callee, target, caller_label(caller_namespace, caller, callee_namespace)) for key, target in ports.items() if isinstance(key, int))
        elif port in ports:
            edges.add((callee_namespace, callee, ports[port], caller_label(caller_namespace, caller, callee_namespace)))
        else:
            problems.append(f"{caller}: {source} points at {callee}:{port}, a port that the Service {callee} does not expose over TCP")

    for namespace, manifests, config_files in envs:
        for manifest in manifests:
            if manifest.get("kind") not in WITH_PODS:
                continue
            pod = pod_template(manifest)
            caller = pod["metadata"]["labels"][NAME]
            for container in pod["spec"]["containers"]:
                for entry in container.get("env") or []:
                    for callee_namespace, callee, port in targets(entry.get("value", ""), known, namespace, bare=True):
                        add(namespace, caller, callee_namespace, callee, port, entry["name"])
            for volume in pod["spec"].get("volumes", []):
                config_map = volume.get("configMap", {}).get("name")
                for key, content in config_files.get(config_map, {}).items():
                    for text in config_strings(content):
                        for callee_namespace, callee, port in targets(text, known, namespace, bare=False):
                            add(namespace, caller, callee_namespace, callee, port, f"{key} of the ConfigMap {config_map}")
        for manifest in manifests:
            source = f"the {manifest.get('kind')} {manifest.get('metadata', {}).get('name')}"
            if manifest.get("kind") == "Backend":
                addresses = [f"{endpoint['fqdn']['hostname']}:{endpoint['fqdn']['port']}" for endpoint in manifest["spec"].get("endpoints", []) if "fqdn" in endpoint]
            elif manifest.get("kind") == "SecurityPolicy":
                addresses = [provider["remoteJWKS"]["uri"] for provider in manifest["spec"].get("jwt", {}).get("providers", []) if "remoteJWKS" in provider]
            else:
                continue
            for address in addresses:
                for callee_namespace, callee, port in targets(address, known, namespace, bare=False):
                    add(namespace, GATEWAY, callee_namespace, callee, port, source)
    return edges, problems


def config_files(path):
    result = {}
    for entry in load(path):
        result.setdefault(entry["configMap"], {})[entry["key"]] = entry["content"]
    return result


def peer_name(peer, namespace):
    labels = peer.get("podSelector", {}).get("matchLabels", {})
    if GATEWAY_POD_LABEL in labels:
        gateway = {GATEWAY_POD_LABEL: "gateway", "gateway.envoyproxy.io/owning-gateway-namespace": namespace}
        expected = {"namespaceSelector": {"matchLabels": {NAMESPACE_LABEL: "envoy-gateway-system"}},
                    "podSelector": {"matchLabels": gateway}}
        return GATEWAY if peer == expected else None
    caller = labels.get(NAME)
    if not caller or peer.get("podSelector") != {"matchLabels": {NAME: caller}}:
        return None
    if set(peer) == {"podSelector"}:
        return caller
    source = peer.get("namespaceSelector", {}).get("matchLabels", {}).get(NAMESPACE_LABEL)
    if source and set(peer) == {"podSelector", "namespaceSelector"} and peer["namespaceSelector"] == {"matchLabels": {NAMESPACE_LABEL: source}}:
        return f"{source}/{caller}"
    return None


def allowed_calls(manifests, namespace):
    known = services(manifests)
    edges, problems, default_deny = set(), [], False
    for manifest in manifests:
        if manifest.get("kind") != "NetworkPolicy":
            continue
        name, spec = manifest["metadata"]["name"], manifest["spec"]
        if spec.get("policyTypes") != ["Ingress"]:
            problems.append(f"NetworkPolicy {name}: policyTypes must be [Ingress]")
        selector = spec.get("podSelector", {})
        if not selector:
            if spec.get("ingress"):
                problems.append(f"NetworkPolicy {name}: selects every pod and allows traffic to them")
            default_deny = True
            continue
        callee = selector.get("matchLabels", {}).get(NAME)
        if callee not in known or selector != {"matchLabels": known[callee]["selector"]}:
            problems.append(f"NetworkPolicy {name}: selects {selector}, which is not the selector of a Service")
            continue
        for rule in spec.get("ingress", []):
            if not rule.get("from") or not rule.get("ports"):
                problems.append(f"NetworkPolicy {name}: a rule without from or ports lets anything reach {callee}")
                continue
            for peer in rule["from"]:
                caller = peer_name(peer, namespace)
                if not caller:
                    problems.append(f"NetworkPolicy {name}: the peer {peer} is neither a workload nor the gateway of {namespace}")
                    continue
                for port in rule["ports"]:
                    if port.get("protocol", "TCP") != "TCP" or "endPort" in port or "port" not in port:
                        problems.append(f"NetworkPolicy {name}: expected one TCP port, got {port}")
                        continue
                    if port["port"] == MANAGEMENT_PORT and caller.split("/")[-1] != SCRAPER:
                        problems.append(f"NetworkPolicy {name}: lets {caller} reach the {MANAGEMENT_PORT} port of {callee}, which only {SCRAPER} may reach")
                    edges.add((callee, port["port"], caller))
    if not default_deny:
        problems.append("no NetworkPolicy denies ingress to every pod by default")
    return edges, problems


def accounts(manifests):
    named = {}
    for manifest in manifests:
        if manifest.get("kind") in WITH_PODS:
            pod = pod_template(manifest)
            workload, account = pod["metadata"]["labels"][NAME], pod["spec"].get("serviceAccountName")
            if account and account != workload:
                named[workload] = account
    return named


def caller_problems(callers, edges, guarded, named=None):
    source = "backend/libs/common/callers.json"
    named = named or {}
    listed = {(callee, caller) for callee, routes in callers.items() for allowed in routes.values() for caller in allowed if callee in guarded}
    called = {(callee, caller) for callee, port, caller in edges if port == "http" and callee in guarded and caller != GATEWAY}
    listed |= {(callee, workload) for callee, workload in called if (callee, named.get(workload)) in listed}
    called |= {(callee, named[workload]) for callee, workload in called if workload in named}
    problems = [f"{caller} calls {callee}, but {source} lists no route of {callee} for it" for callee, caller in sorted(called - listed)]
    problems += [f"{source} lets {caller} call {callee}, but nothing in deploy/envs makes that call" for callee, caller in sorted(listed - called)]
    return problems


def values_yaml(edges):
    gateway, calls = {}, {}
    for callee, port, caller in sorted(edges, key=str):
        if caller == GATEWAY:
            gateway.setdefault(callee, []).append(port)
        else:
            calls.setdefault(callee, {}).setdefault(port, []).append(caller)
    lines = ["gateway:" if gateway else "gateway: {}"]
    lines += [f"  {callee}: [{', '.join(str(port) for port in sorted(ports, key=str))}]" for callee, ports in sorted(gateway.items())]
    lines.append("calls:")
    for callee, ports in sorted(calls.items()):
        lines.append(f"  {callee}:")
        lines += [f"    {port}: [{', '.join(sorted(callers))}]" for port, callers in sorted(ports.items(), key=lambda item: str(item[0]))]
    return "\n".join(lines) + "\n"
