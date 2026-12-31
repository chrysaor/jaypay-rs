from base64 import b64encode
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys

from operator_rehearsal import require, validate

NS = "jp-operator-guard"
CONTROLLER = "lab-controller"
CONFIG = "trivy-operator-trivy-config"
VALUES = (Path(__file__).resolve().parents[2] / "deploy/examples/trivy-operator/values.json").read_bytes()
require(hashlib.sha256(VALUES).hexdigest() == "388a7d056b6ff70286351c23afffb940983f2d5a00e0f3d9250b4aad399fcdc2")
SETTINGS = json.loads(VALUES)
validate(SETTINGS)
TARGET = "docker.io/library/alpine@sha256:30e6d35703c578ee703230b9dc87ada2ba958c1928615ac8a674fcbbcbb0f281"


def image(values):
    item = values["image"]
    return f'{item["registry"]}/{item["repository"]}:{item["tag"]}'


SCANNER = image(SETTINGS["trivy"])
PINNED = {
    "trivy.repository": SCANNER.split(":")[0],
    "trivy.tag": SETTINGS["trivy"]["image"]["tag"],
    "trivy.imagePullPolicy": "IfNotPresent",
    "trivy.additionalVulnerabilityReportFields": "",
    "trivy.severity": "UNKNOWN,LOW,MEDIUM,HIGH,CRITICAL",
    "trivy.slow": "true",
    "trivy.skipJavaDBUpdate": "false",
    "trivy.includeDevDeps": "false",
    "trivy.imageScanCacheDir": "/tmp/trivy/.cache",
    "trivy.filesystemScanCacheDir": "/var/trivyoperator/trivy-db",
    "trivy.dbRepository": "mirror.gcr.io/aquasec/trivy-db",
    "trivy.javaDbRepository": "mirror.gcr.io/aquasec/trivy-java-db",
    "trivy.command": "image",
    "trivy.sbomSources": "",
    "trivy.dbRepositoryInsecure": "false",
    "trivy.useBuiltinRegoPolicies": "false",
    "trivy.useEmbeddedRegoPolicies": "true",
    "trivy.supportedConfigAuditKinds": "Workload,Service,Role,ClusterRole,NetworkPolicy,Ingress,LimitRange,ResourceQuota,PersistentVolume,PersistentVolumeClaim",
    "trivy.timeout": "5m0s",
    "trivy.mode": "Standalone",
    "trivy.resources.requests.cpu": "100m",
    "trivy.resources.requests.memory": "256Mi",
    "trivy.resources.limits.cpu": "500m",
    "trivy.resources.limits.memory": "512Mi",
}
BOOTSTRAP = {k: PINNED[k] for k in (
    "trivy.severity", "trivy.slow", "trivy.mode", "trivy.timeout", "trivy.dbRepository", "trivy.javaDbRepository",
    "trivy.supportedConfigAuditKinds", "trivy.resources.requests.cpu", "trivy.resources.limits.cpu")}
BOOTSTRAP.update({
    "trivy.repository": "mirror.gcr.io/aquasec/trivy",
    "trivy.tag": "0.77.0",
    "trivy.useBuiltinRegoPolicies": "true",
    "trivy.resources.requests.memory": "100M",
    "trivy.resources.limits.memory": "500M",
})


def user(name):
    return "system:serviceaccount:" + NS + ":" + name


def workload(controller):
    name = CONTROLLER if controller else "scanner"
    values = SETTINGS if controller else SETTINGS["trivy"]
    container = dict(name=name, image=image(values), imagePullPolicy="IfNotPresent", resources=deepcopy(values["resources"]),
                     securityContext=dict(runAsNonRoot=True, runAsUser=65534, readOnlyRootFilesystem=True,
                                          allowPrivilegeEscalation=False, capabilities=dict(drop=["ALL"]),
                                          seccompProfile=dict(type="RuntimeDefault")))
    if not controller:
        container.update(command=["trivy"], args=["image", "--skip-db-update", "--offline-scan", TARGET])
    return dict(restartPolicy="Never", serviceAccountName=name, automountServiceAccountToken=False,
                enableServiceLinks=False, containers=[container])


def fixtures():
    def entry(actor, name, kind, **kwargs):
        obj = dict(apiVersion="batch/v1" if kind == "Job" else "v1", kind=kind,
                   metadata=dict(namespace=NS, name=name), **kwargs)
        return dict(user=user(actor), object=obj)

    def pod(controller):
        name = "controller" if controller else "scanner"
        row = entry("lab-replica" if controller else "lab-job", name, "Pod", spec=workload(controller))
        row["object"]["metadata"].update(
            labels={"lab": name},
            ownerReferences=[dict(apiVersion="apps/v1" if controller else "batch/v1",
                                  kind="ReplicaSet" if controller else "Job",
                                  name="operator" if controller else "scan",
                                  uid="10000000-0000-4000-8000-00000000000" + str(int(controller)), controller=True)])
        return row

    labels = dict(lab="scanner")
    template = dict(metadata=dict(labels=labels), spec=workload(False))
    job = dict(manualSelector=True, selector=dict(matchLabels=labels), template=template,
               backoffLimit=0, completions=1, parallelism=1, activeDeadlineSeconds=300)
    scan = entry(CONTROLLER, "scan", "Job", spec=job)
    scan["object"]["metadata"]["labels"] = labels.copy()
    return [entry(CONTROLLER, CONFIG, "ConfigMap", data=BOOTSTRAP),
            entry(CONTROLLER, CONFIG, "Secret", type="Opaque"),
            scan, pod(True), pod(False)]


def cases():
    for row in fixtures():
        yield dict(row, allow=True)
        yield dict(row, allow=False, user=user("lab-job" if row["user"] == user(CONTROLLER) else CONTROLLER))
        data = row["object"]
        yield dict(row, allow=False, object=dict(data, metadata=dict(data["metadata"], annotations={"unexpected": "1"})))
        if data["kind"] == "ConfigMap":
            for change in (dict(BOOTSTRAP, other="1"), dict(BOOTSTRAP, **{"trivy.tag": "latest"}),
                           dict(PINNED, other="1")):
                yield dict(row, allow=False, object=dict(data, data=change))
        elif data["kind"] == "Secret":
            yield dict(row, allow=False, object=dict(data, data={"unexpected": b64encode(NS.encode()).decode()}))
        else:
            for mutate in changes():
                copy = deepcopy(data)
                spec = copy["spec"]
                if data["kind"] == "Job":
                    spec = spec["template"]["spec"]
                mutate(spec)
                yield dict(row, object=copy, allow=False)
            if data["kind"] == "Job":
                yield dict(row, allow=False, object=dict(data, spec=dict(data["spec"], backoffLimit=1)))
            else:
                owner = deepcopy(data)
                owner["metadata"]["ownerReferences"][0]["uid"] = "20000000-0000-4000-8000-000000000000"
                yield dict(row, allow=False, object=owner)
                labels = deepcopy(data)
                labels["metadata"]["labels"]["lab"] = "other"
                yield dict(row, allow=False, object=labels)


def changes():
    return (
        lambda p: p.update(serviceAccountName=CONTROLLER if p["serviceAccountName"] == "scanner" else "scanner"),
        lambda p: p.update(automountServiceAccountToken=True),
        lambda p: p.update(volumes=[dict(name="extra", hostPath=dict(path="/tmp"))]),
        lambda p: p["containers"][0].update(image="docker.io/aquasec/trivy:latest"),
        lambda p: p["containers"][0].update(command=["other"]),
        lambda p: p["containers"][0].update(envFrom=[dict(secretRef=dict(name="other"))]),
        lambda p: p["containers"][0].update(livenessProbe={"exec": {"command": ["other"]}}),
        lambda p: p["containers"][0]["resources"]["limits"].update(memory="1Gi"),
    )


def encode(value):
    return json.dumps(value, separators=(",", ":"))


def cel(value):
    if isinstance(value, dict):
        return "{" + ",".join(encode(k) + ":dyn(" + cel(v) + ")" for k, v in value.items()) + "}"
    if isinstance(value, list):
        return "[" + ",".join(cel(item) for item in value) + "]"
    return encode(value)


def match(row):
    obj = row["object"]
    meta = obj["metadata"]
    checks = ["request.userInfo.username==" + encode(row["user"]),
              "object.metadata.name==" + encode(meta["name"])]
    for field in ["labels", "ownerReferences"]:
        key = "object.metadata." + field
        checks.append("dyn(" + key + ")==" + cel(meta[field]) if field in meta else "!has(" + key + ")")
    if obj["kind"] == "ConfigMap":
        checks.extend(["object.data==" + encode(PINNED), "!has(object.binaryData)", "!has(object.immutable)"])
    elif obj["kind"] == "Secret":
        checks.extend(['object.type=="Opaque"', "!has(object.data)", "!has(object.stringData)", "!has(object.immutable)"])
    else:
        checks.append("dyn(object.spec)==" + cel(defaulted(obj)))
    return "(" + " && ".join(checks) + ")"


def policies():
    def pair(kind, name, group, resources, **spec):
        rule = dict(apiGroups=[group], apiVersions=["v1"], resources=resources, scope="Namespaced",
                    operations=["CREATE", "UPDATE"])
        constraints = dict(resourceRules=[rule], namespaceSelector={"matchLabels": {"kubernetes.io/metadata.name": NS}},
                           objectSelector={}, matchPolicy="Equivalent")
        common = dict(apiVersion="admissionregistration.k8s.io/v1", metadata=dict(name=NS + "-" + name))
        target = dict(policyName=common["metadata"]["name"])
        if kind == "ValidatingAdmissionPolicy":
            target.update(validationActions=["Deny"])
        else:
            spec.update(reinvocationPolicy="Never")
        return [dict(common, kind=kind, spec=dict(failurePolicy="Fail", matchConstraints=constraints, **spec)),
                dict(common, kind=kind + "Binding", spec=target)]

    guard = 'request.dryRun && request.operation=="CREATE" && request.namespace==' + encode(NS)
    bootstrap = [guard, "request.userInfo.username==" + encode(user(CONTROLLER)),
                 "object.metadata.name==" + encode(CONFIG), "object.data==" + encode(BOOTSTRAP)]
    patch = '[JSONPatch{op:"replace",path:"/data",value:' + encode(PINNED) + '}]'
    entries = pair("MutatingAdmissionPolicy", "bootstrap", "", ["configmaps"],
                   matchConditions=[dict(name="defaults", expression=" && ".join(bootstrap))],
                   mutations=[dict(patchType="JSONPatch", jsonPatch=dict(expression=patch))])
    for kind, group, resources in (("Job", "batch", ["jobs"]), ("Pod", "", ["pods", "pods/ephemeralcontainers"]),
                                   ("Secret", "", ["secrets"]), ("ConfigMap", "", ["configmaps"])):
        profiles = [match(row) for row in fixtures() if row["object"]["kind"] == kind]
        checks = [guard, "!has(object.metadata.annotations) && !has(object.metadata.finalizers)",
                  " || ".join(profiles)]
        entries.extend(pair("ValidatingAdmissionPolicy", resources[0], group, resources,
                            validations=[dict(expression=x, message="Outside the guarded trial") for x in checks]))
    return entries


def defaulted(obj):
    spec = deepcopy(obj["spec"])
    if obj["kind"] == "Job":
        spec.update(completionMode="NonIndexed", podReplacementPolicy="TerminatingOrFailed", suspend=False)
        pod = spec["template"]["spec"]
    else:
        pod = spec
        pod.update(priority=0, preemptionPolicy="PreemptLowerPriority", tolerations=[
            dict(key="node.kubernetes.io/" + reason, operator="Exists", effect="NoExecute", tolerationSeconds=300)
            for reason in ("not-ready", "unreachable")])
    pod.update(dnsPolicy="ClusterFirst", schedulerName="default-scheduler", securityContext={},
               serviceAccount=pod["serviceAccountName"], terminationGracePeriodSeconds=30)
    pod["containers"][0].update(terminationMessagePath="/dev/termination-log", terminationMessagePolicy="File")
    return spec


def verify(items, installed=False):
    expected = {(item["kind"], item["metadata"]["name"]): item for item in policies()}
    for item in items:
        metadata = item["metadata"]
        key = (item["kind"], metadata["name"])
        if not metadata["name"].startswith(NS + "-"):
            continue
        require(key in expected)
        template = expected.pop(key)
        require(not metadata.get("deletionTimestamp") and item["apiVersion"] == template["apiVersion"])
        require(item["spec"] == template["spec"])
        if installed and item["kind"] == "ValidatingAdmissionPolicy":
            require(item["status"]["observedGeneration"] == metadata["generation"])
            require(not item["status"].get("typeChecking", {}).get("expressionWarnings"))
    require(not expected)


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["policies"]:
            print(encode(dict(apiVersion="v1", kind="List", items=policies())))
        case ["cases"]:
            print(encode(list(cases())))
        case ["check"]:
            verify(json.load(sys.stdin)["items"], installed=True)
        case []:
            verify(policies())
            print(encode(dict(policies=len(policies()) // 2, cases=len(list(cases())), dry_run_only=True)))
        case _:
            sys.exit("Unknown Operator guard operation")
