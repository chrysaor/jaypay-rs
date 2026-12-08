#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verify"))

import admission_policy


def kubectl(context, *args, stdin=None):
    return subprocess.run(["kubectl", "--context", context, *args], input=stdin, capture_output=True, text=True)


def read_object(context, kind, name):
    result = kubectl(context, "get", kind, name, "--output", "json")
    if result.returncode != 0:
        sys.exit(f"admission-check: FAILED: the cluster has no {kind} {name}: {result.stderr.strip()}")
    return json.loads(result.stdout)


def main():
    root, namespace, context = sys.argv[1:4]
    with open(os.path.join(root, "infra", "docker", "otel-collector", "Dockerfile"), encoding="utf-8") as handle:
        image = re.search(r"^FROM (busybox:\S+)", handle.read(), re.MULTILINE).group(1)
    names = [admission_policy.name(namespace, rule) for rule in admission_policy.RULES]
    policies = [read_object(context, admission_policy.POLICY, name) for name in names]
    bindings = [read_object(context, admission_policy.BINDING, name) for name in names]
    problems = [problem for policy in policies for problem in admission_policy.type_check_problems(policy)]
    actions = admission_policy.actions(namespace, bindings)
    pods = [(None, admission_policy.conforming_pod(namespace, image)), *admission_policy.breaking_pods(namespace, image).items()]
    for rule, pod in pods:
        result = kubectl(context, "apply", "--dry-run=server", "--filename", "-", stdin=json.dumps(pod))
        problems += admission_policy.outcome_problems(rule, names, actions, namespace, result.returncode, result.stdout + result.stderr)
    for problem in problems:
        print(f"admission-check: {namespace}: {problem}")
    if problems:
        sys.exit(f"admission-check: FAILED: {len(problems)} answer(s) of the API server differ from the bindings of {namespace}")
    print(f"admission-check: PASSED: in {namespace} the API server accepts a pod that keeps the rules, and "
          + ", ".join(f"{rule}: {'/'.join(actions[rule])}" for rule in admission_policy.RULES))


if __name__ == "__main__":
    main()
