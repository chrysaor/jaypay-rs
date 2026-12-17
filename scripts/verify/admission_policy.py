import re

GROUP = "admissionregistration.k8s.io"
POLICY = "ValidatingAdmissionPolicy"
BINDING = "ValidatingAdmissionPolicyBinding"
RULES = ("pinned-image", "non-root", "memory-limit")
ACTIONS = {"Deny", "Warn", "Audit"}
NAMESPACE_LABEL = "kubernetes.io/metadata.name"
POD_RULE = {"apiGroups": [""], "apiVersions": ["v1"], "operations": ["CREATE", "UPDATE"], "resources": ["pods", "pods/ephemeralcontainers"]}
DIGEST = re.compile(r"@sha256:[0-9a-f]{64}$")
PROBE = "admission-probe"
REFUSING_ENVS = ("dev", "prod")


def name(namespace, rule):
    return f"jaypay-{namespace}-{rule}"


def allowed_cluster_resources(namespace):
    return [{"group": GROUP, "kind": kind, "name": name(namespace, "*")} for kind in (POLICY, BINDING)]


def named(manifests, kind):
    return {manifest["metadata"]["name"]: manifest for manifest in manifests if manifest.get("kind") == kind}


def policy_problems(policy_name, spec):
    problems = []
    if spec.get("failurePolicy") != "Fail":
        problems.append(f"the policy {policy_name} must have the failurePolicy Fail")
    if (spec.get("matchConstraints") or {}).get("resourceRules") != [POD_RULE]:
        problems.append(f"the policy {policy_name} must match the creation and the update of pods and pods/ephemeralcontainers")
    validations = spec.get("validations") or []
    if not validations or any(not validation.get("expression") or not validation.get("message") for validation in validations):
        problems.append(f"the policy {policy_name} needs an expression and a message in every validation")
    return problems


def binding_problems(namespace, binding_name, spec):
    problems = []
    if spec.get("policyName") != binding_name:
        problems.append(f"the binding {binding_name} binds {spec.get('policyName')}")
    actions = spec.get("validationActions") or []
    if not actions or set(actions) - ACTIONS or {"Deny", "Warn"} <= set(actions):
        problems.append(f"the binding {binding_name} has the actions {actions}, which must be Deny, Warn or Audit without Deny and Warn together")
    if spec.get("matchResources") != {"namespaceSelector": {"matchLabels": {NAMESPACE_LABEL: namespace}}}:
        problems.append(f"the binding {binding_name} must select the namespace {namespace} and nothing else")
    return problems


def problems(namespace, manifests):
    found = []
    policies, bindings = named(manifests, POLICY), named(manifests, BINDING)
    expected = [name(namespace, rule) for rule in RULES]
    for kind, rendered in ((POLICY, policies), (BINDING, bindings)):
        found += [f"no {kind} {wanted}" for wanted in expected if wanted not in rendered]
        found += [f"the {kind} {other} is not one of the rules of {namespace}" for other in sorted(set(rendered) - set(expected))]
    for wanted in expected:
        if wanted in policies:
            found += policy_problems(wanted, policies[wanted]["spec"])
        if wanted in bindings:
            found += binding_problems(namespace, wanted, bindings[wanted]["spec"])
    for project_name, project in sorted(named(manifests, "AppProject").items()):
        if project["spec"].get("clusterResourceWhitelist") != allowed_cluster_resources(namespace):
            found.append(f"the AppProject {project_name} must allow exactly the ValidatingAdmissionPolicies and their bindings named {name(namespace, '*')}")
    return found


def actions(namespace, manifests):
    bindings = named(manifests, BINDING)
    return {rule: bindings[name(namespace, rule)]["spec"]["validationActions"] for rule in RULES if name(namespace, rule) in bindings}


def action_problems(namespace, manifests, wanted):
    return [f"the binding {name(namespace, rule)} has the actions {rule_actions}, not {wanted}"
            for rule, rule_actions in actions(namespace, manifests).items() if wanted not in rule_actions]


def type_check_problems(policy):
    warnings = ((policy.get("status") or {}).get("typeChecking") or {}).get("expressionWarnings") or []
    return [f"the API server found an error in {warning.get('fieldRef')} of {policy['metadata']['name']}: {warning.get('warning')}" for warning in warnings]


def conforming_pod(namespace, image):
    return {
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": PROBE, "namespace": namespace},
        "spec": {
            "automountServiceAccountToken": False,
            "securityContext": {"runAsNonRoot": True, "runAsUser": 65534, "runAsGroup": 65534, "seccompProfile": {"type": "RuntimeDefault"}},
            "containers": [{
                "name": PROBE,
                "image": image,
                "command": ["sleep", "1"],
                "resources": {"requests": {"cpu": "10m", "memory": "16Mi"}, "limits": {"memory": "16Mi"}},
                "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True, "capabilities": {"drop": ["ALL"]}},
            }],
        },
    }


def breaking_pods(namespace, image):
    by_tag, as_root, unlimited = (conforming_pod(namespace, image) for _ in RULES)
    by_tag["spec"]["containers"][0]["image"] = image.split("@", 1)[0]
    as_root["spec"]["securityContext"].update({"runAsNonRoot": False, "runAsUser": 0})
    del unlimited["spec"]["containers"][0]["resources"]["limits"]
    return dict(zip(RULES, (by_tag, as_root, unlimited)))


def broken_rules(pod, unpinned=()):
    pod_context = pod.get("securityContext") or {}
    kept = [*pod["containers"], *(pod.get("initContainers") or [])]
    every = [*kept, *(pod.get("ephemeralContainers") or [])]

    def runs_as_root(container):
        context = container.get("securityContext") or {}
        return context.get("runAsNonRoot", pod_context.get("runAsNonRoot")) is not True or context.get("runAsUser", pod_context.get("runAsUser")) == 0

    def may_gain_privileges(container):
        return (container.get("securityContext") or {}).get("allowPrivilegeEscalation") is not False

    broken = {
        "pinned-image": any(not DIGEST.search(container["image"]) and not any(container["image"].startswith(prefix) for prefix in unpinned) for container in every),
        "non-root": any(runs_as_root(container) or may_gain_privileges(container) for container in every),
        "memory-limit": any("memory" not in ((container.get("resources") or {}).get("limits") or {}) for container in kept),
    }
    return [rule for rule in RULES if broken[rule]]


def outcome_problems(rule, names, rule_actions, namespace, returncode, output):
    said = output.strip()
    pod = f"the pod that breaks {rule or 'no rule'}"
    own = name(namespace, rule) if rule else None
    others = [other for other in names if other != own and f"'{other}'" in output]
    if others:
        return [f"{pod} {'also ' if rule else ''}set off {', '.join(others)}: {said}"]
    if rule is None:
        return [] if returncode == 0 else [f"{pod} was not accepted: {said}"]
    wanted = rule_actions.get(rule) or []
    refused = returncode != 0 and f"'{own}'" in output and "denied request" in output
    warned = any(line.startswith("Warning:") and f"'{own}'" in line for line in output.splitlines())
    if "Deny" in wanted:
        return [] if refused else [f"{pod} was not refused by {own}: {said}"]
    if returncode != 0:
        return [f"{pod} was refused, but its binding only warns: {said}"]
    if "Warn" in wanted and not warned:
        return [f"{pod} got no warning of {own}: {said}"]
    return []
