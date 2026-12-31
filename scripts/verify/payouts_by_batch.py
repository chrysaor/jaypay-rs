#!/usr/bin/env python3
from workload import pod_template

IDENTITY = "SERVICE_IDENTITY"
PROVEN = "proven"
MONEY, BANKING, PAYMENT, REMITTANCE = "money-service", "banking-service", "payment-service", "remittance-service"
SERVICES = (BANKING, MONEY, PAYMENT, REMITTANCE)
PAYS_WITH = (MONEY, BANKING, REMITTANCE)
REMITTANCES = "SERVICE_REMITTANCE_URL"


def problems(where, environments):
    found = []
    for service in SERVICES:
        if service not in environments:
            continue
        values = environments[service]
        if service == BANKING and not values.get(REMITTANCES):
            found.append(f"{where}/{service}: {REMITTANCES} is not set, so the service refuses to start: "
                         f"it takes a transfer of a member only with the proof of remittance-service")
        if service == PAYMENT:
            missing = [other for other in PAYS_WITH if other not in environments]
            if missing:
                found.append(f"{where}/{service}: it is deployed without {' and '.join(missing)}, so no merchant is paid: "
                             f"payment-service pays by batch only, and a batch is recorded and granted by money-service "
                             f"and sent by banking-service, which asks remittance-service to prove a transfer of a member")
        if values.get(IDENTITY) != PROVEN:
            found.append(f"{where}/{service}: {IDENTITY} is {values.get(IDENTITY) or 'not set'}, and the routes of the batches, "
                         f"of the payout accounts and of the proofs answer 403 to a caller whose name is not proven, "
                         f"so no batch leaves and a transfer of a member is refused")
    return found


def of_manifests(manifests):
    return {manifest["metadata"]["name"]: {entry["name"]: entry["value"]
                                           for entry in pod_template(manifest)["spec"]["containers"][0].get("env") or []
                                           if "value" in entry}
            for manifest in manifests if manifest.get("kind") == "Deployment" and manifest["metadata"]["name"] in SERVICES}


def of_compose(services):
    return {name: dict(service.get("environment") or {}) for name, service in services.items() if name in SERVICES}
