#!/usr/bin/env python3
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verify"))

import admission_policy
import attestation_policy


def kubectl(context, *args, stdin=None):
    return subprocess.run(["kubectl", "--context", context, *args], input=stdin, capture_output=True, text=True)


def fail(message):
    sys.exit(f"attestation-check: FAILED: {message}")


def attested_image(root, context, namespace):
    ours = f"{attestation_policy.registry(root)}/jaypay-rs-"
    result = kubectl(context, "--namespace", namespace, "get", "deployments", "--output", "json")
    if result.returncode != 0:
        fail(f"the Deployments of {namespace} cannot be read: {result.stderr.strip()}")
    running = sorted({container["image"] for item in json.loads(result.stdout)["items"] for container in item["spec"]["template"]["spec"]["containers"] if container["image"].startswith(ours)})
    return running[0] if running else f"{attestation_policy.registry(root)}/{attestation_policy.WITH_PROVENANCE}"


def main():
    root, namespace, context = sys.argv[1:4]
    result = kubectl(context, "get", "namespace", namespace, "--output", "json")
    if result.returncode != 0:
        fail(f"the namespace {namespace} cannot be read: {result.stderr.strip()}")
    mode = json.loads(result.stdout)["metadata"].get("labels", {}).get(attestation_policy.LABEL)
    if mode not in attestation_policy.MODES:
        fail(f"the namespace {namespace} is not labelled {attestation_policy.LABEL}={' or '.join(attestation_policy.MODES)}")
    name = attestation_policy.MODES[mode][0]
    result = kubectl(context, "get", attestation_policy.POLICY, name, "--output", "json")
    if result.returncode != 0:
        fail(f"the cluster has no {attestation_policy.POLICY} {name}: {result.stderr.strip()}")
    attested = attested_image(root, context, namespace)
    problems = []
    for has_provenance, image in ((True, attested), (False, f"{attestation_policy.registry(root)}/{attestation_policy.WITHOUT_PROVENANCE}")):
        pod = admission_policy.conforming_pod(namespace, image)
        result = kubectl(context, "apply", "--dry-run=server", "--filename", "-", stdin=json.dumps(pod))
        problems += attestation_policy.outcome_problems(mode, has_provenance, result.returncode, result.stdout + result.stderr)
    for problem in problems:
        print(f"attestation-check: {namespace}: {problem}")
    if problems:
        fail(f"{len(problems)} answer(s) of the API server differ from {name}")
    print(f"attestation-check: PASSED: in {namespace} the API server accepts {attested}, and the image of {attestation_policy.WITHOUT_PROVENANCE.split('@')[0]}, which has no provenance, gets: {mode}")


if __name__ == "__main__":
    main()
