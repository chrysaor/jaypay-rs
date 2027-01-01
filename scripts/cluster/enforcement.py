#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys
import time

NAMESPACE = "jaypay-policy-enforcement"
LISTENER = "listener"
CALLER = "caller"
CONTROL = "control"
PORT = 8080
NAME = "app.kubernetes.io/name"


class Failed(Exception):
    pass


def pod(namespace, name, image, command):
    return {
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": name, "namespace": namespace, "labels": {NAME: name}},
        "spec": {
            "automountServiceAccountToken": False,
            "enableServiceLinks": False,
            "terminationGracePeriodSeconds": 0,
            "securityContext": {"runAsNonRoot": True, "runAsUser": 65534, "runAsGroup": 65534, "seccompProfile": {"type": "RuntimeDefault"}},
            "containers": [{
                "name": name,
                "image": image,
                "command": ["sh", "-c", command],
                "resources": {"requests": {"cpu": "10m", "memory": "16Mi"}, "limits": {"memory": "16Mi"}},
                "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True, "capabilities": {"drop": ["ALL"]}},
            }],
        },
    }


def allow_control_only(namespace):
    return {
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {"name": "allow-control-only", "namespace": namespace},
        "spec": {
            "podSelector": {"matchLabels": {NAME: LISTENER}},
            "policyTypes": ["Ingress"],
            "ingress": [{
                "from": [{"podSelector": {"matchLabels": {NAME: CONTROL}}}],
                "ports": [{"port": PORT, "protocol": "TCP"}],
            }],
        },
    }


def pods(namespace, image):
    return [
        pod(namespace, LISTENER, image, f"exec httpd -f -p {PORT}"),
        pod(namespace, CALLER, image, "exec sleep 900"),
        pod(namespace, CONTROL, image, "exec sleep 900"),
    ]


def reaches(kubectl, namespace, caller, address):
    probe = (
        'nc -w 2 "$1" "$2" </dev/null >/dev/null 2>&1; '
        'case $? in 0) echo open ;; 1) echo closed ;; *) exit 1 ;; esac'
    )
    result = kubectl("--namespace", namespace, "exec", caller, "--", "sh", "-c", probe, "probe", address, str(PORT), check=False)
    state = result.stdout.strip()
    if result.returncode != 0 or state not in ("open", "closed"):
        raise Failed(f"could not measure the connection from {caller} to the listener")
    return state == "open"


def check(kubectl, image, sleep=time.sleep, tries=24):
    namespace = f"{NAMESPACE}-{os.urandom(8).hex()}"

    def becomes(wanted):
        for attempt in range(tries):
            if reaches(kubectl, namespace, CALLER, address) == wanted and reaches(kubectl, namespace, CONTROL, address):
                if wanted or not reaches(kubectl, namespace, CALLER, address):
                    return True
            if attempt + 1 < tries:
                sleep(5)
        return False

    kubectl("create", "namespace", namespace)
    try:
        for item in pods(namespace, image):
            kubectl("apply", "--filename", "-", stdin=json.dumps(item))
        kubectl("--namespace", namespace, "wait", "--for=condition=Ready", f"pod/{LISTENER}", f"pod/{CALLER}", f"pod/{CONTROL}", "--timeout=300s")
        address = kubectl("--namespace", namespace, "get", "pod", LISTENER, "--output", "jsonpath={.status.podIP}").stdout.strip()
        if not address:
            raise Failed("the listener pod has no address")
        if not becomes(True):
            raise Failed("both pods must reach the listener before any NetworkPolicy, otherwise the check proves nothing")
        policy = allow_control_only(namespace)
        kubectl("apply", "--filename", "-", stdin=json.dumps(policy))
        if not becomes(False):
            raise Failed(
                "the cluster does not enforce NetworkPolicy as expected: only the control pod should reach the listener. "
                "On EKS the add-on vpc-cni needs enableNetworkPolicy, which the module cluster sets"
            )
        kubectl("--namespace", namespace, "delete", "networkpolicy", policy["metadata"]["name"])
        if not becomes(True):
            raise Failed("both pods must reach the listener after the NetworkPolicy is removed")
    finally:
        kubectl("delete", "namespace", namespace, "--ignore-not-found", "--wait=false")


def main():
    root, context = sys.argv[1:3]
    with open(os.path.join(root, "infra", "docker", "otel-collector", "Dockerfile"), encoding="utf-8") as handle:
        image = re.search(r"^FROM (busybox:\S+)", handle.read(), re.MULTILINE).group(1)

    def kubectl(*args, stdin=None, check=True):
        result = subprocess.run(["kubectl", "--context", context, *args], input=stdin, capture_output=True, text=True)
        if check and result.returncode != 0:
            raise Failed(f"kubectl {' '.join(args)}: {result.stderr.strip()}")
        return result

    try:
        check(kubectl, image, tries=max(1, int(os.environ.get("K8S_ENFORCEMENT_SECONDS", "120")) // 5))
    except Failed as failure:
        sys.exit(f"cluster: FAILED: {failure}")
    print("cluster: NetworkPolicy is enforced: only the allowed caller reached the listener during the check and both reached it before and after")


if __name__ == "__main__":
    main()
