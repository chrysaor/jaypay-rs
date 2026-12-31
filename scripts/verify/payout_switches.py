#!/usr/bin/env python3
from workload import pod_template

IDENTITY = "SERVICE_IDENTITY"
PROVEN = "proven"
WITHOUT_A_SWITCH = "the payout by batch, which has no switch,"
MONEY, BANKING, PAYMENT, REMITTANCE = "money-service", "banking-service", "payment-service", "remittance-service"
SWITCHES = {
    MONEY: ("MONEY_PAYOUT_DISPATCH_GRANTS", "PAYOUT_DECIDING_ROUNDS"),
    BANKING: ("BANKING_PAYOUT_ACCOUNTS", "BANKING_PREPARE_PAYOUTS", "BANKING_SIMULATE_PAYOUTS", "BANKING_DELIVER_PAYOUT_EVIDENCE"),
    PAYMENT: (),
    REMITTANCE: ("REMITTANCE_TRANSFER_PROOFS",),
}
NEEDS = (
    (BANKING, "BANKING_SIMULATE_PAYOUTS", ((BANKING, "BANKING_PREPARE_PAYOUTS"),), "so the service refuses to start"),
    (BANKING, "BANKING_PREPARE_PAYOUTS", ((BANKING, "BANKING_PAYOUT_ACCOUNTS"), (BANKING, "SERVICE_REMITTANCE_URL")),
     "so the service refuses to start"),
    (BANKING, "BANKING_PREPARE_PAYOUTS", ((REMITTANCE, "REMITTANCE_TRANSFER_PROOFS"),),
     "so banking-service gets no proof of a transfer of a member and every such remittance stays TRANSFERRING"),
    (PAYMENT, WITHOUT_A_SWITCH,
     ((MONEY, "MONEY_PAYOUT_DISPATCH_GRANTS"), (MONEY, "PAYOUT_DECIDING_ROUNDS"), (BANKING, "BANKING_PAYOUT_ACCOUNTS"),
      (BANKING, "BANKING_PREPARE_PAYOUTS"), (BANKING, "BANKING_SIMULATE_PAYOUTS"), (BANKING, "BANKING_DELIVER_PAYOUT_EVIDENCE")),
     "so no merchant is paid: payment-service has no other way to pay one, and a payout account is not designated, "
     "a batch is not granted, not sent, not booked or its round never ends, "
     "see the order of the switches in docs/runbooks/payout-sender-cutover.md"),
)
ALL = {name for names in SWITCHES.values() for name in names}


def held(environments, service, name):
    if name == WITHOUT_A_SWITCH:
        return service in environments
    value = (environments.get(service) or {}).get(name)
    return value == "true" if name in ALL else bool(value)


def problems(where, environments):
    found = []
    for service in sorted(SWITCHES):
        if service not in environments:
            continue
        values = environments[service]
        for name in SWITCHES[service]:
            value = values.get(name)
            if value is not None and value.strip() not in ("true", "false"):
                found.append(f"{where}/{service}: {name} is {value}, and the service refuses to start with anything but true or false")
        for of, name, needs, then in NEEDS:
            if of != service or not held(environments, service, name):
                continue
            missing = [f"{needed} of {at}" for at, needed in needs if not held(environments, at, needed)]
            if missing:
                found.append(f"{where}/{service}: {name} is on without {' and '.join(missing)}, {then}")
        on = [name for name in SWITCHES[service] if held(environments, service, name)] or [
            name for of, name, _, _ in NEEDS if of == service and name == WITHOUT_A_SWITCH]
        if on and values.get(IDENTITY) != PROVEN:
            found.append(f"{where}/{service}: {' and '.join(on)} {'is' if len(on) == 1 else 'are'} on while {IDENTITY} is "
                         f"{values.get(IDENTITY) or 'not set'}, and the routes of the batches, of the payout accounts and of the proofs "
                         f"answer 403 to a caller whose name is not proven, so no batch leaves and a transfer of a member is refused")
    return found


def of_manifests(manifests):
    return {manifest["metadata"]["name"]: {entry["name"]: entry["value"]
                                           for entry in pod_template(manifest)["spec"]["containers"][0].get("env") or []
                                           if "value" in entry}
            for manifest in manifests if manifest.get("kind") == "Deployment" and manifest["metadata"]["name"] in SWITCHES}


def of_compose(services):
    return {name: dict(service.get("environment") or {}) for name, service in services.items() if name in SWITCHES}
