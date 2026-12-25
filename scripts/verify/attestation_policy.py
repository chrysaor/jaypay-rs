import json
import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "release"))

import release_candidate

POLICY = "ImageValidatingPolicy"
LABEL = "jaypay/image-provenance"
ISSUER = "https://token.actions.githubusercontent.com"
REKOR = "https://rekor.sigstore.dev"
CONTROLLER = "kyverno-admission-controller"
MODES = {"deny": ("jaypay-provenance-deny", "Deny"), "warn": ("jaypay-provenance-warn", "Warn")}
OVERLAYS = {"local": ({"deny": "Ignore", "warn": "Ignore"}, 1), "cluster": ({"deny": "Fail", "warn": "Ignore"}, 2)}
PODS = {"apiGroups": [""], "apiVersions": ["v1"], "operations": ["CREATE", "UPDATE"], "resources": ["pods", "pods/ephemeralcontainers"]}
IMAGES_CHANGE = {
    "name": "images-change",
    "expression": "request.operation == 'CREATE' || (has(request.subResource) && request.subResource == 'ephemeralcontainers')"
    " || object.spec.containers.map(c, c.image) != oldObject.spec.containers.map(c, c.image)"
    " || (has(object.spec.initContainers) ? object.spec.initContainers.map(c, c.image) : [])"
    " != (has(oldObject.spec.initContainers) ? oldObject.spec.initContainers.map(c, c.image) : [])",
}
WITH_PROVENANCE = "jaypay-rs-banking-service:v0.19.0@sha256:9d7134b75b71899b6cd252bcc27d0da97538d305f6e93cccb4bd692daa15eedd"
WITHOUT_PROVENANCE = "jaypay-rs-banking-service:v0.18.0@sha256:dfe9b5a2eed9449ffeb6fd5958ecd830f74b7828f20809c6babeeb3d9a4b4205"


def registry(root):
    with open(os.path.join(root, "Makefile"), encoding="utf-8") as handle:
        return re.search(r"^REGISTRY \?= *(\S+)", handle.read(), re.MULTILINE).group(1)


def source(root):
    return f"{registry(root).split('/', 1)[1]}/jaypay-rs"


def load(path):
    with open(path, encoding="utf-8") as handle:
        return [json.loads(line) for line in handle if line.strip()]


def named(manifests, kind, name):
    return [manifest for manifest in manifests if manifest.get("kind") == kind and manifest["metadata"]["name"] == name]


def subject_problems(root, pattern):
    signer = f"https://github.com/{source(root)}/{release_candidate.Attestations.WORKFLOW}"
    accepted = [f"{signer}@refs/heads/release/1.2.3"]
    refused = [
        f"https://github.com/{source(root)}/.github/workflows/ci.yml@refs/heads/release/1.2.3",
        f"https://github.com/{source(root)}-fork/{release_candidate.Attestations.WORKFLOW}@refs/heads/release/1.2.3",
        f"https://example.com/{signer}@refs/heads/release/1.2.3",
        f"{signer}@refs/heads/main",
        f"{signer}@refs/heads/backport/1.2.3-7",
        f"{signer}@refs/heads/feature/1-release",
        f"{signer}@refs/heads/release/1.2.3-unreviewed",
        f"{signer}@refs/pull/1/merge",
        f"{signer}@refs/tags/v1.2.3",
    ]
    try:
        expression = re.compile(pattern)
    except re.error as error:
        return [f"its subjectRegExp {pattern} is no regular expression: {error}"]
    return [f"its subjectRegExp {pattern} refuses {subject}, which {release_candidate.Attestations.WORKFLOW} of {source(root)} signs as" for subject in accepted if not expression.search(subject)] + [
        f"its subjectRegExp {pattern} accepts {subject}, which is not {release_candidate.Attestations.WORKFLOW} of {source(root)}" for subject in refused if expression.search(subject)
    ]


def verification_problems(root, spec):
    problems = []
    glob = f"{registry(root)}/jaypay-rs-*"
    if spec.get("matchImageReferences") != [{"glob": glob}]:
        problems.append(f"it must match the images {glob} and no other, not {spec.get('matchImageReferences')}")
    attestors = spec.get("attestors") or []
    if len(attestors) != 1:
        return problems + [f"it must have one attestor, not {len(attestors)}"]
    attestor = attestors[0]
    cosign = attestor.get("cosign") or {}
    keyless = cosign.get("keyless") or {}
    identities = keyless.get("identities") or []
    if set(attestor) != {"name", "cosign"} or set(cosign) != {"keyless", "ctlog"} or cosign.get("ctlog") != {"url": REKOR} or set(keyless) != {"identities"}:
        problems.append(f"its attestor must be cosign keyless with the transparency log {REKOR} and the public roots of Sigstore, and nothing else")
    if len(identities) != 1 or identities[0].get("issuer") != ISSUER or set(identities[0]) != {"issuer", "subjectRegExp"}:
        problems.append(f"its attestor must accept one keyless identity issued by {ISSUER}")
    else:
        problems += subject_problems(root, identities[0].get("subjectRegExp", ""))
    attestations = spec.get("attestations") or []
    if [attestation.get("intoto", {}).get("type") for attestation in attestations] != [release_candidate.Attestations.PROVENANCE]:
        return problems + [f"it must require one attestation of the predicate type {release_candidate.Attestations.PROVENANCE}"]
    call = f"verifyAttestationSignatures(image, attestations.{attestations[0]['name']}, [attestors.{attestor['name']}])"
    expressions = [validation.get("expression", "") for validation in spec.get("validations") or []]
    every = f"images.all(kind, images[kind].all(image, {call} > 0))"
    if expressions != [every]:
        problems.append(f"it must have one validation, {every}, that checks the image of every container, init container and ephemeral container")
    return problems


def policy_problems(root, mode, failure, policy):
    spec = policy["spec"]
    action = MODES[mode][1]
    problems = []
    if spec.get("validationActions") != [action]:
        problems.append(f"its validationActions are {spec.get('validationActions')}, not [{action}]")
    if spec.get("failurePolicy") != failure:
        problems.append(f"it sets failurePolicy {spec.get('failurePolicy')}, not {failure}")
    constraints = spec.get("matchConstraints") or {}
    if constraints.get("namespaceSelector") != {"matchLabels": {LABEL: mode}}:
        problems.append(f"it must select the namespaces labelled {LABEL}={mode} and no other")
    if spec.get("matchConditions") != [IMAGES_CHANGE]:
        problems.append("it must skip an update that changes no image with the match condition images-change, so that a pod can lose a finalizer while the registry or the log cannot be reached")
    if constraints.get("resourceRules") != [PODS]:
        problems.append("it must check the creation and the update of every pod and of its ephemeral containers and nothing else")
    return problems + verification_problems(root, spec)


def check_of(policy):
    spec = {key: value for key, value in policy["spec"].items() if key not in ("validationActions", "failurePolicy")}
    spec["matchConstraints"] = {key: value for key, value in spec.get("matchConstraints", {}).items() if key != "namespaceSelector"}
    return json.dumps(spec, sort_keys=True)


def is_policy(manifest):
    return manifest.get("kind", "").endswith("Policy") and manifest.get("apiVersion", "").split("/")[0] in ("policies.kyverno.io", "kyverno.io")


def disruption_problems(manifests, deployment, replicas):
    pods = deployment["spec"]["selector"]["matchLabels"]
    budgets = [manifest for manifest in manifests if manifest.get("kind") == "PodDisruptionBudget" and manifest["spec"].get("selector") == {"matchLabels": pods}]
    if replicas == 1:
        return [f"a PodDisruptionBudget covers the one replica of {CONTROLLER} and blocks the drain of its node"] if budgets else []
    found = []
    if [budget["spec"].get("minAvailable") for budget in budgets] != [replicas - 1] or any("maxUnavailable" in budget["spec"] for budget in budgets):
        found.append(f"{CONTROLLER} runs {replicas} replicas and needs one PodDisruptionBudget of its pods with minAvailable {replicas - 1}, so that a drain never takes every replica")
    spread = deployment["spec"]["template"]["spec"].get("topologySpreadConstraints") or []
    if not any(constraint.get("topologyKey") == "kubernetes.io/hostname" and constraint.get("labelSelector") == {"matchLabels": pods} for constraint in spread):
        found.append(f"{CONTROLLER} runs {replicas} replicas and needs a topologySpreadConstraint over kubernetes.io/hostname for its pods")
    return found


def problems(root, overlay, manifests):
    failures, replicas = OVERLAYS[overlay]
    found = []
    policies = []
    for mode, (name, _) in sorted(MODES.items()):
        rendered = named(manifests, POLICY, name)
        if len(rendered) != 1:
            found.append(f"renders {len(rendered)} {POLICY} {name}, not one")
        for policy in rendered:
            policies.append(policy)
            found += [f"the {POLICY} {name}: {problem}" for problem in policy_problems(root, mode, failures[mode], policy)]
    names = [name for name, _ in MODES.values()]
    if len({check_of(policy) for policy in policies}) > 1:
        found.append(f"the {POLICY} {' and '.join(names)} must check the same images in the same way and differ only in their action, failurePolicy and namespaces")
    others = sorted(f"{manifest['kind']} {manifest['metadata']['name']}" for manifest in manifests if is_policy(manifest) and manifest["metadata"]["name"] not in names)
    if others:
        found.append(f"renders the policies {', '.join(others)}, and only the two image policies may run")
    deployments = sorted(manifest["metadata"]["name"] for manifest in manifests if manifest.get("kind") == "Deployment")
    if deployments != [CONTROLLER]:
        found.append(f"runs the Deployments {', '.join(deployments)}, not only {CONTROLLER}: turn the background, cleanup and reports controllers off")
    for deployment in named(manifests, "Deployment", CONTROLLER):
        if deployment["spec"].get("replicas") != replicas:
            found.append(f"runs {deployment['spec'].get('replicas')} replicas of {CONTROLLER}, not {replicas}")
        args = deployment["spec"]["template"]["spec"]["containers"][0].get("args") or []
        found += disruption_problems(manifests, deployment, replicas)
        if "--admissionReports=false" not in args:
            found.append(f"{CONTROLLER} writes admission reports, and without the reports controller nothing removes them: set features.admissionReports.enabled false")
    return found


def outcome_problems(mode, attested, returncode, output):
    said = output.strip()
    name = MODES[mode][0]
    if attested:
        return [] if returncode == 0 and name not in output else [f"the pod of an image with provenance was not accepted as it is: {said}"]
    if mode == "deny":
        return [] if returncode != 0 and name in output else [f"the pod of an image without provenance was not refused by {name}: {said}"]
    if returncode != 0:
        return [f"the pod of an image without provenance was refused, but {name} only warns: {said}"]
    warned = any(line.startswith("Warning:") and name in line for line in output.splitlines())
    return [] if warned else [f"the pod of an image without provenance got no warning of {name}: {said}"]
