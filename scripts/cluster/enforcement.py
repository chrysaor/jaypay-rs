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
PORT = 8080
NAME = "app.kubernetes.io/name"


class Failed(Exception):
    pass


def pod(name, image, command):
    return {
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": name, "namespace": NAMESPACE, "labels": {NAME: name}},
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


def refuse_every_caller():
    return {
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {"name": "refuse-every-caller", "namespace": NAMESPACE},
        "spec": {"podSelector": {"matchLabels": {NAME: LISTENER}}, "policyTypes": ["Ingress"]},
    }


def objects(image):
    return [
        {"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": NAMESPACE}},
        pod(LISTENER, image, f"httpd -p {PORT} && exec sleep 900"),
        pod(CALLER, image, "exec sleep 900"),
    ]


def reaches(kubectl, address):
    return kubectl("--namespace", NAMESPACE, "exec", CALLER, "--", "nc", "-w", "2", address, str(PORT), check=False).returncode == 0


def becomes(wanted, kubectl, address, tries, sleep):
    for attempt in range(tries):
        if reaches(kubectl, address) == wanted:
            return True
        if attempt + 1 < tries:
            sleep(5)
    return False


def check(kubectl, image, sleep=time.sleep, tries=24):
    kubectl("wait", "--for=delete", f"namespace/{NAMESPACE}", "--timeout=180s", check=False)
    try:
        for item in objects(image):
            kubectl("apply", "--filename", "-", stdin=json.dumps(item))
        kubectl("--namespace", NAMESPACE, "wait", "--for=condition=Ready", f"pod/{LISTENER}", f"pod/{CALLER}", "--timeout=300s")
        address = kubectl("--namespace", NAMESPACE, "get", "pod", LISTENER, "--output", "jsonpath={.status.podIP}").stdout.strip()
        if not address:
            raise Failed("the listener pod has no address")
        if not becomes(True, kubectl, address, tries, sleep):
            raise Failed("the caller pod does not reach the listener pod before any NetworkPolicy, so the check proves nothing")
        kubectl("apply", "--filename", "-", stdin=json.dumps(refuse_every_caller()))
        if not becomes(False, kubectl, address, tries, sleep):
            raise Failed(
                "the cluster does not enforce NetworkPolicy: a pod still reaches a pod whose policy refuses every caller. "
                "On EKS the add-on vpc-cni needs enableNetworkPolicy, which the module cluster sets"
            )
    finally:
        kubectl("delete", "namespace", NAMESPACE, "--ignore-not-found", "--wait=false", check=False)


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
    print("cluster: NetworkPolicy is enforced: a pod reached another pod, and no longer did once a policy refused every caller")


if __name__ == "__main__":
    main()
