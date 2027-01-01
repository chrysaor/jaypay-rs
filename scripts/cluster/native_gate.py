import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/verify"))

import admission_policy


def documents(text):
    decoder = json.JSONDecoder()
    while text.strip():
        document, end = decoder.raw_decode(text.lstrip())
        yield document
        text = text.lstrip()[end:]


def indexed(objects):
    return {(item["kind"], item["metadata"]["name"]): item for item in objects}


def verify_specs(namespace, desired, current):
    expected, live = indexed(desired), indexed(current)
    if (len(desired) != 2 * len(admission_policy.RULES) or len(current) != len(desired)
            or admission_policy.problems(namespace, desired) or expected.keys() != live.keys()):
        raise ValueError("expected the three native policies and their bindings")
    for (kind, name), item in live.items():
        meta = item["metadata"]
        if meta.get("deletionTimestamp"):
            raise ValueError(f"{name} is being deleted")
        spec = item["spec"]
        if kind == admission_policy.POLICY:
            status = item.get("status") or {}
            if (not meta.get("generation") or status.get("observedGeneration") != meta["generation"]
                    or admission_policy.type_check_problems(item)):
                raise ValueError(f"{name} has not passed type checking at the current generation")
            match = spec["matchConstraints"]
            if match.get("namespaceSelector") == {}:
                del match["namespaceSelector"]
            for rule in match["resourceRules"]:
                if rule.get("scope") == "*":
                    del rule["scope"]
        else:
            if set(spec["validationActions"]) != {"Deny", "Audit"}:
                raise ValueError(f"{name} must deny and audit")
            match = spec["matchResources"]
        if match.get("objectSelector") == {}:
            del match["objectSelector"]
        if match.get("matchPolicy") == "Equivalent":
            del match["matchPolicy"]
        if spec != expected[kind, name]["spec"]:
            raise ValueError(f"{kind} {name} does not match the reviewed chart")


def check(context, namespace):
    if not context or namespace not in ("dev", "platform", "prod"):
        raise ValueError("expected a cluster context and an external namespace")
    kubectl = ["kubectl", "--context", context]
    manifest = ["--filename", f"build/cluster/{namespace}-native.yaml", "--output", "json"]
    desired = subprocess.run([*kubectl, "create", "--dry-run=client", "--validate=false", *manifest],
                             capture_output=True, text=True, check=True, timeout=30)
    current = subprocess.run([*kubectl, "get", *manifest], capture_output=True, text=True, check=True, timeout=30)
    verify_specs(namespace, list(documents(desired.stdout)), json.loads(current.stdout)["items"])
    dockerfile = (ROOT / "infra/docker/otel-collector/Dockerfile").read_text()
    image = re.search(r"^FROM (busybox:\S+)", dockerfile, re.MULTILINE).group(1)
    good = admission_policy.conforming_pod(namespace, image)
    escalation = admission_policy.conforming_pod(namespace, image)
    escalation["spec"]["containers"][0]["securityContext"]["allowPrivilegeEscalation"] = True
    invalid = admission_policy.breaking_pods(namespace, image)
    for rule, pod in [(None, good), *invalid.items(), ("non-root", escalation)]:
        result = subprocess.run([*kubectl, "create", "--dry-run=server", "--filename", "-"],
                                input=json.dumps(pod), capture_output=True, text=True, timeout=30)
        if rule is None:
            if result.returncode:
                raise ValueError("the API server refused the compliant Pod")
        else:
            name = admission_policy.name(namespace, rule)
            denial = f"ValidatingAdmissionPolicy '{name}' with binding '{name}' denied request:"
            if result.returncode == 0 or denial not in result.stderr:
                raise ValueError(f"the API server did not prove enforcement of {name}")


if __name__ == "__main__":
    try:
        check(*sys.argv[1:])
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError) as error:
        raise SystemExit(f"native admission check failed: {error}") from None
