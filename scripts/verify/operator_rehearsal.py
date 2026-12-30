import hashlib
import json
from pathlib import Path
import re
import sys

CHART = "4a0ba2c97dd546fad3d4cd13ebe8139b007876a30904ad50e92b779017bd8aca"
RENDER = "b1ed07c41dd32b364cc282317a05d56e2c2c6191873412420dcc99626786ea44"
VALUES = Path("deploy/examples/trivy-operator/values.json")


def require(condition):
    if not condition:
        raise ValueError("Unreviewed Trivy Operator rehearsal input or output")


def verify_chart(content):
    require(hashlib.sha256(content).hexdigest() == CHART)


def validate(values):
    require(values["targetNamespaces"] == "dev")
    require(values["rbac"]["create"] is False and values["serviceAccount"]["create"] is False)
    require(values["automountServiceAccountToken"] is False)
    require(values["trivyOperator"]["scanJobAutomountServiceAccountToken"] == "false")
    operator = values["operator"]
    require(operator["replicas"] == 0 and operator["scanJobsConcurrentLimit"] == 1)
    require(operator["accessGlobalSecretsAndServiceAccount"] is False)
    require(operator["vulnerabilityScannerEnabled"] is True)
    for key in ("sbomGeneration", "configAuditScanner", "rbacAssessmentScanner",
                "infraAssessmentScanner", "clusterCompliance", "exposedSecretScanner"):
        require(operator[key + "Enabled"] is False)
    for section in (values, values["trivy"]):
        require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+@sha256:[0-9a-f]{64}", section["image"]["tag"]))


def verify_render(content):
    require(hashlib.sha256(content).hexdigest() == RENDER)
    lines = content.splitlines()
    roles = lines.count(b"kind: ClusterRole")
    crds = lines.count(b"kind: CustomResourceDefinition")
    require(roles == 3 and crds == 12)
    require(lines.count(b'    rbac.authorization.k8s.io/aggregate-to-view: "true"') == roles)
    require(b"  replicas: 0" in lines and b"      automountServiceAccountToken: false" in lines)
    require(b'  scanJob.automountServiceAccountToken: "false"' in lines)
    print(json.dumps(dict(installation="blocked", aggregate_roles=roles, crds=crds, replicas=0)))


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["checksum"]:
            print(CHART)
        case ["inputs", path]:
            verify_chart(Path(path).read_bytes())
            validate(json.loads(VALUES.read_bytes()))
        case ["render"]:
            verify_render(sys.stdin.buffer.read())
        case _:
            sys.exit("Unknown Operator rehearsal operation")
