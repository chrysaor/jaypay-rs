#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verify"))

import network_policy

PROBE = "policy-probe"
OUTSIDE_NAMESPACE = "jaypay-policy-probe"
OUTSIDE_LABEL = "frontend-admin"
STRANGER = f"a pod labelled {OUTSIDE_LABEL} in the namespace {OUTSIDE_NAMESPACE}"
CONTROL = "127.0.0.1:8079"
RATE_LIMIT_STORE = "valkey.envoy-gateway-system.svc.cluster.local:6379"
REACH = r'''
if command -v nc >/dev/null 2>&1; then tool=nc
elif command -v bash >/dev/null 2>&1 && command -v timeout >/dev/null 2>&1; then tool=bash
elif [ -x /busybox ]; then tool=busybox
else echo untestable; exit 0; fi
for target in "$@"; do
  (
    host=${target%:*} port=${target#*:}
    if [ "$tool" = nc ]; then nc -w 2 "$host" "$port" </dev/null >/dev/null 2>&1
    elif [ "$tool" = busybox ]; then /busybox nc -w 2 "$host" "$port" </dev/null >/dev/null 2>&1
    else timeout 2 bash -c "exec 3<>/dev/tcp/$host/$port" 2>/dev/null; fi
    case $? in
      0) echo "$target open" ;;
      132 | 134 | 135 | 139) echo "$target crashed" ;;
      *) echo "$target closed" ;;
    esac
  ) &
done
wait
'''


def kubectl(context, *args, stdin=None, check=True):
    result = subprocess.run(["kubectl", "--context", context, *args], input=stdin, capture_output=True, text=True)
    if check and result.returncode != 0:
        sys.exit(f"policy-check: FAILED: kubectl {' '.join(args)}: {result.stderr.strip()}")
    return result


def probe_pod(namespace, label, image, name=PROBE):
    return {
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": name, "namespace": namespace, "labels": {network_policy.NAME: label}},
        "spec": {
            "automountServiceAccountToken": False,
            "enableServiceLinks": False,
            "terminationGracePeriodSeconds": 0,
            "securityContext": {"runAsNonRoot": True, "runAsUser": 65534, "runAsGroup": 65534, "seccompProfile": {"type": "RuntimeDefault"}},
            "containers": [{
                "name": PROBE,
                "image": image,
                "command": ["sh", "-c", f"httpd -p {CONTROL} && exec sleep 600"],
                "resources": {"requests": {"cpu": "10m", "memory": "16Mi"}, "limits": {"memory": "16Mi"}},
                "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True, "capabilities": {"drop": ["ALL"]}},
            }],
        },
    }


def outside_callers(manifests, inactive_namespaces=()):
    found = {}
    for manifest in manifests:
        if manifest.get("kind") != "NetworkPolicy":
            continue
        for rule in manifest["spec"].get("ingress", []):
            for peer in rule["from"]:
                if "namespaceSelector" in peer:
                    labels = peer["podSelector"]["matchLabels"]
                    namespace = peer["namespaceSelector"]["matchLabels"]["kubernetes.io/metadata.name"]
                    if namespace in inactive_namespaces:
                        continue
                    selector = ",".join(f"{key}={value}" for key, value in sorted(labels.items()))
                    name = network_policy.GATEWAY if network_policy.GATEWAY_POD_LABEL in labels else f"{namespace}/{labels[network_policy.NAME]}"
                    found[name] = (namespace, selector)
    return found


def one_shot_callers(jobs):
    return {
        job["spec"]["template"]["metadata"]["labels"][network_policy.NAME]
        for job in jobs
        if network_policy.NAME in job["spec"]["template"]["metadata"].get("labels", {})
    }


def jobs_of(context, namespace):
    return json.loads(kubectl(context, "--namespace", namespace, "get", "jobs", "--output", "json").stdout)["items"]


def stand_in_name(caller):
    return f"{PROBE}-as-{caller.rsplit('/', 1)[-1]}"


def first_running_pod(context, namespace, selector):
    args = ["--namespace", namespace, "get", "pods", "--selector", selector, "--field-selector", "status.phase=Running", "--output", "json"]
    pods = [pod["metadata"]["name"] for pod in json.loads(kubectl(context, *args).stdout)["items"] if pod["metadata"].get("deletionTimestamp") is None]
    if not pods:
        sys.exit(f"policy-check: FAILED: no running pod in {namespace} matches {selector}")
    return pods[0]


def running_pods(context, namespace, selector=None):
    args = ["--namespace", namespace, "get", "pods", "--field-selector", "status.phase=Running", "--output", "json"]
    pods = {}
    for pod in json.loads(kubectl(context, *args, *(["--selector", selector] if selector else [])).stdout)["items"]:
        name = pod["metadata"].get("labels", {}).get(network_policy.NAME)
        if name and pod["metadata"].get("deletionTimestamp") is None:
            pods.setdefault(name, pod["metadata"]["name"])
    return pods


def outcome_of(output):
    if output.strip() == "untestable":
        return None
    return dict(line.rsplit(" ", 1) for line in output.splitlines() if line.strip())


def guest_container(name, image, targets):
    return {"spec": {"ephemeralContainers": [{
        "name": name,
        "image": image,
        "command": ["sh", "-c", REACH, "reach", *targets],
        "securityContext": {
            "runAsNonRoot": True, "runAsUser": 65534, "runAsGroup": 65534, "allowPrivilegeEscalation": False,
            "readOnlyRootFilesystem": True, "capabilities": {"drop": ["ALL"]}, "seccompProfile": {"type": "RuntimeDefault"},
        },
    }]}}


def reach_as_guest(context, namespace, pod, targets, image):
    name = f"{PROBE}-{os.urandom(3).hex()}"
    patched = kubectl(context, "--namespace", namespace, "patch", "pod", pod, "--subresource", "ephemeralcontainers",
                      "--patch", json.dumps(guest_container(name, image, targets)), check=False)
    if patched.returncode != 0:
        print(f"policy-check: no guest container in {pod}: {patched.stderr.strip()}")
        return None
    finished = f'jsonpath={{.status.ephemeralContainerStatuses[?(@.name=="{name}")].state.terminated.exitCode}}'
    deadline = time.monotonic() + 120
    while kubectl(context, "--namespace", namespace, "get", "pod", pod, "--output", finished, check=False).stdout.strip() != "0":
        if time.monotonic() > deadline:
            print(f"policy-check: the guest container {name} in {pod} did not finish in 120s")
            return None
        time.sleep(1)
    return outcome_of(kubectl(context, "--namespace", namespace, "logs", pod, "--container", name).stdout)


def reach(context, namespace, pod, targets, image):
    for shell in (["sh"], ["/busybox", "sh"]):
        result = kubectl(context, "--namespace", namespace, "exec", pod, "--", *shell, "-c", REACH, "reach", *targets, check=False)
        if result.returncode not in (126, 127):
            break
    if result.returncode != 0 or result.stdout.strip() == "untestable":
        return reach_as_guest(context, namespace, pod, targets, image)
    return outcome_of(result.stdout)


def required_callers(root, manifests):
    apps = os.path.join(root, "frontend", "apps")
    sites = {f"frontend-{app}" for app in os.listdir(apps) if os.path.isdir(os.path.join(apps, app))}
    deployed = {manifest["metadata"]["name"] for manifest in manifests if manifest.get("kind") == "Deployment"}
    if not sites & deployed:
        return {PROBE, STRANGER}
    return {PROBE, STRANGER, network_policy.GATEWAY, *sites}


def judge(results, targets, allowed, required):
    failures, opened, refused, tested = [], 0, 0, set()
    for name, identity, probe, outcome in results:
        if outcome is None:
            continue
        tested.add(name)
        if probe and outcome.get(CONTROL) != "open":
            failures.append(f"{name} cannot open its own listener on {CONTROL}, so its refused connections prove nothing")
        for target, (service, port) in targets.items():
            want = "open" if (service, port, identity) in allowed else "closed"
            got = outcome.get(target, "missing")
            if got != want:
                failures.append(f"{name} -> {target}: {got}, expected {want}")
            elif want == "open":
                opened += 1
            else:
                refused += 1
    present = {name for name, *_ in results}
    for name in sorted(required - tested):
        if name in present:
            failures.append(f"{name} has neither nc nor bash and took no guest container, so the check could not run from it")
        else:
            failures.append(f"{name} has no running pod, so the check could not run from it")
    return failures, opened, refused


def main():
    root, rendered, namespace, context, *inactive_namespaces = sys.argv[1:]
    manifests = network_policy.load(rendered)
    allowed, problems = network_policy.allowed_calls(manifests)
    if problems:
        sys.exit("policy-check: FAILED: " + "; ".join(problems))
    with open(os.path.join(root, "infra", "docker", "otel-collector", "Dockerfile"), encoding="utf-8") as handle:
        image = re.search(r"^FROM (busybox:\S+)", handle.read(), re.MULTILINE).group(1)
    targets = {}
    for service, spec in sorted(network_policy.services(manifests).items()):
        for port, target in spec["ports"].items():
            if isinstance(port, int):
                targets[f"{service}.{namespace}.svc.cluster.local:{port}"] = (service, target)
    targets[RATE_LIMIT_STORE] = ("valkey", "valkey")

    outside = outside_callers(manifests, inactive_namespaces)
    kubectl(context, "wait", "--for=delete", f"namespace/{OUTSIDE_NAMESPACE}", "--timeout=180s", check=False)
    kubectl(context, "apply", "--filename", "-", stdin=json.dumps({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": OUTSIDE_NAMESPACE}}))
    stand_ins = []
    try:
        for probe_namespace, label in ((namespace, PROBE), (OUTSIDE_NAMESPACE, OUTSIDE_LABEL)):
            kubectl(context, "apply", "--filename", "-", stdin=json.dumps(probe_pod(probe_namespace, label, image)))
        for probe_namespace in (namespace, OUTSIDE_NAMESPACE):
            kubectl(context, "--namespace", probe_namespace, "wait", "--for=condition=Ready", f"pod/{PROBE}", "--timeout=180s")

        running = running_pods(context, namespace)
        callers = [(name, namespace, pod, name) for name, pod in sorted(running.items())]
        for job in sorted(one_shot_callers(jobs_of(context, namespace)) - set(running)):
            stand_in = stand_in_name(job)
            stand_ins.append((namespace, stand_in))
            kubectl(context, "apply", "--filename", "-", stdin=json.dumps(probe_pod(namespace, job, image, stand_in)))
            kubectl(context, "--namespace", namespace, "wait", "--for=condition=Ready", f"pod/{stand_in}", "--timeout=180s")
            callers.append((job, namespace, stand_in, job))
        callers.append((STRANGER, OUTSIDE_NAMESPACE, PROBE, None))
        one_shots = {}
        for caller, (caller_namespace, selector) in sorted(outside.items()):
            if caller_namespace not in one_shots:
                one_shots[caller_namespace] = one_shot_callers(jobs_of(context, caller_namespace))
            if caller.rsplit("/", 1)[-1] in one_shots[caller_namespace]:
                stand_in = stand_in_name(caller)
                stand_ins.append((caller_namespace, stand_in))
                kubectl(context, "apply", "--filename", "-", stdin=json.dumps(probe_pod(caller_namespace, caller.rsplit("/", 1)[-1], image, stand_in)))
                kubectl(context, "--namespace", caller_namespace, "wait", "--for=condition=Ready", f"pod/{stand_in}", "--timeout=180s")
                callers.append((caller, caller_namespace, stand_in, caller))
            else:
                callers.append((caller, caller_namespace, first_running_pod(context, caller_namespace, selector), caller))

        results = []
        for name, pod_namespace, pod, identity in callers:
            outcome = reach(context, pod_namespace, pod, [*targets, *([CONTROL] if pod == PROBE else [])], image)
            results.append((name, identity, pod == PROBE, outcome))
            if outcome is not None:
                print(f"policy-check: {name}: reaches {sorted({service for target, (service, port) in targets.items() if outcome.get(target) == 'open'})}")
        untestable = [name for name, _, _, outcome in results if outcome is None]
        if untestable:
            print(f"policy-check: no nc or bash and no guest container in {', '.join(untestable)}, skipped as callers")
        failures, opened, refused = judge(results, targets, allowed, required_callers(root, manifests))
        for failure in failures:
            print(f"policy-check: {failure}")
        if failures:
            sys.exit(f"policy-check: FAILED: {len(failures)} connection(s) differ from the NetworkPolicies")
        print(f"policy-check: PASSED: {opened} allowed connections opened and {refused} other connections refused, "
              f"from {len(callers) - len(untestable)} callers to {len(targets)} Service ports")
    finally:
        kubectl(context, "--namespace", namespace, "delete", "pod", PROBE, "--ignore-not-found", "--wait=false", check=False)
        for stand_in_namespace, stand_in in stand_ins:
            kubectl(context, "--namespace", stand_in_namespace, "delete", "pod", stand_in, "--ignore-not-found", "--wait=false", check=False)
        kubectl(context, "delete", "namespace", OUTSIDE_NAMESPACE, "--ignore-not-found", "--wait=false", check=False)


if __name__ == "__main__":
    main()
