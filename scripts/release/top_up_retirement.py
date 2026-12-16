#!/usr/bin/env python3
import argparse
import hashlib
import json
import sys
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime

NOTICE_SET_PREFIX = b"jaypay-legacy-notices/1\n"
NOTICE_EVIDENCE_PREFIX = b"jaypay-legacy-notice-evidence/1\n"
DRAIN_VERSION = 2
SERVICES = ("money-service", "wallet-service", "money-query-service")
TIMEOUT_SECONDS = 10


class Refused(Exception):
    pass


def http_fetch(url, headers):
    request = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as answered:
        return answered.code, answered.read()
    except (urllib.error.URLError, TimeoutError, OSError) as unanswered:
        raise Refused(f"{url} did not answer: {unanswered}") from unanswered


class Services:
    def __init__(self, fetch, money, wallet, money_query, named):
        self.fetch = fetch
        self.bases = {"money": money, "wallet": wallet, "money-query": money_query}
        self.headers = {**named, "Accept": "application/json"}

    def read(self, service, path, query=None):
        base = self.bases[service]
        if not base:
            raise Refused(f"no address of {service} was given")
        url = base.rstrip("/") + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        status, body = self.fetch(url, self.headers)
        if status != 200:
            raise Refused(f"{url} answered {status}: {body[:300]!r}")
        try:
            answer = json.loads(body)
        except ValueError as unreadable:
            raise Refused(f"{url} answered no JSON: {body[:300]!r}") from unreadable
        if not isinstance(answer, dict):
            raise Refused(f"{url} answered {answer!r}, not an object")
        return answer

    def pages(self, service, path, items):
        found, after = [], None
        while True:
            query = {"size": "100"}
            if after:
                query["after"] = after
            page = self.read(service, path, query)
            found.extend(page.get(items) or [])
            after = page.get("nextAfter")
            if not after:
                return found


def notice_set_digest(notices):
    digest = hashlib.sha256(NOTICE_SET_PREFIX)
    for notice in sorted(notices, key=lambda notice: notice["messageId"]):
        line = "\t".join(
            str(notice[field])
            for field in ("messageId", "requestId", "membershipId", "amount", "rechargedAt")
        )
        digest.update(line.encode() + b"\n")
    return digest.hexdigest()


def notice_evidence_digest(evidence):
    digest = hashlib.sha256(NOTICE_EVIDENCE_PREFIX)
    for message_id, proof in sorted(evidence.items()):
        digest.update(f"{message_id}\t{proof}\n".encode())
    return digest.hexdigest()


def proof_of(answer):
    state = answer.get("state")
    if answer.get("parked"):
        return None, "an open parked record of money-query-service holds it"
    if state == "APPLIED":
        return f"APPLIED {answer.get('appliedAt')}", None
    if state == "WAITING_APPLIED":
        return f"WAITING_APPLIED {answer.get('addedTo')}", None
    if state == "CLOSED" and answer.get("closedCode") == "ALREADY_COUNTED" and answer.get("corroborated") is True:
        return "CLOSED ALREADY_COUNTED", None
    if state == "CLOSED":
        return None, f"closed with {answer.get('closedCode')} without the receipt that it was counted"
    return None, f"is {state}"


def instant(text):
    try:
        return datetime.fromisoformat(text.replace("Z", "+00:00"))
    except (AttributeError, ValueError):
        return None


def before_the_admission_closed(text, closed_at):
    at = instant(text)
    return at is None or at < closed_at


def check_notices(services):
    state = services.read("money", "/money/top-up-retirement")
    closed_at = instant(state.get("admissionClosedAt"))
    if not closed_at:
        raise Refused("money-service still admits top-ups, so the set of legacy notices is not final")
    listed = services.read("money", "/money/top-up-retirement/notices")
    notices = listed.get("notices") or []
    if listed.get("count") != len(notices):
        raise Refused(f"money-service counted {listed.get('count')} notices and listed {len(notices)}")
    digest = notice_set_digest(notices)
    if digest != listed.get("digest"):
        raise Refused(f"the notices hash to {digest}, money-service answered {listed.get('digest')}")
    problems, evidence = [], {}
    for notice in notices:
        message_id = notice["messageId"]
        answer = services.read("money-query", f"/money/query/messages/{urllib.parse.quote(message_id)}")
        if answer.get("messageId") != message_id:
            raise Refused(f"money-query-service answered {answer.get('messageId')} for {message_id}")
        proof, problem = proof_of(answer)
        if problem:
            problems.append(f"notice {message_id} of {notice['requestId']} {problem}")
        else:
            evidence[message_id] = proof
    for waiting in services.pages("money-query", "/money/query/recharges-waiting-for-address", "recharges"):
        if before_the_admission_closed(waiting.get("rechargedAt"), closed_at):
            problems.append(
                f"recharge {waiting.get('rechargingRequestId')} of message {waiting.get('messageId')} "
                "still waits for an address and was credited before the admission closed"
            )
    for record in services.pages("money-query", "/money/query/parked-records", "records"):
        try:
            value = json.loads(record.get("value") or "")
        except ValueError:
            value = None
        if not isinstance(value, dict) or before_the_admission_closed(value.get("rechargedAt"), closed_at):
            problems.append(
                f"parked record {record.get('topic')}/{record.get('partition')}/{record.get('offset')} "
                "is open and may hold a recharge from before the admission closed"
            )
    if problems:
        raise Refused("the legacy notices are not all applied:\n  " + "\n  ".join(problems))
    return {
        "noticesExpected": len(notices),
        "noticeSetDigest": digest,
        "noticeEvidenceDigest": notice_evidence_digest(evidence),
    }


def image_digest(image_id):
    return image_id.rsplit("@", 1)[-1] if "@" in image_id else image_id


def check_workloads(pods, deployments, expected):
    problems = []
    seen = {service: 0 for service in SERVICES}
    for pod in pods.get("items", []):
        name = pod["metadata"].get("labels", {}).get("app.kubernetes.io/name")
        if name not in seen:
            continue
        seen[name] += 1
        pod_name = pod["metadata"]["name"]
        if pod["metadata"].get("deletionTimestamp"):
            problems.append(f"{pod_name} is terminating")
        statuses = pod.get("status", {}).get("containerStatuses") or []
        if not statuses:
            problems.append(f"{pod_name} runs no container yet")
        for status in statuses:
            if status.get("name") != name:
                continue
            if not status.get("ready"):
                problems.append(f"{pod_name} is not ready")
            if image_digest(status.get("imageID", "")) != expected.get(name):
                problems.append(f"{pod_name} runs {status.get('imageID')}, not {expected.get(name)}")
    for service, count in seen.items():
        if count == 0:
            problems.append(f"no pod of {service} runs")
    for deployment in deployments.get("items", []):
        name = deployment["metadata"]["name"]
        if name not in seen:
            continue
        spec, status = deployment.get("spec", {}), deployment.get("status", {})
        wanted = spec.get("replicas", 1)
        rolled = (
            status.get("observedGeneration") == deployment["metadata"].get("generation")
            and status.get("updatedReplicas") == wanted
            and status.get("readyReplicas") == wanted
            and status.get("replicas") == wanted
        )
        if not rolled:
            problems.append(f"the rollout of {name} is not finished")
    return problems


def check_before_post(services, pods, deployments, expected):
    problems = check_workloads(pods, deployments, expected)
    state = services.read("money", "/money/top-up-retirement")
    drain = state.get("drain") or {}
    if not state.get("admissionClosedAt"):
        problems.append("money-service still admits top-ups")
    if drain.get("version") != DRAIN_VERSION or drain.get("drained") is not True:
        problems.append(f"money-service has work of old top-ups left: {json.dumps(drain, sort_keys=True)}")
    services.read("wallet", "/wallet/handover-comparisons")
    if problems:
        raise Refused("the old top-ups cannot be retired yet:\n  " + "\n  ".join(problems))
    return {"retired": bool(state.get("retired")), "drain": drain}


def check_before_removal(services):
    state = services.read("money", "/money/top-up-retirement")
    record = state.get("record") or {}
    retirement_id = record.get("retirementId")
    if not state.get("retired") or not retirement_id:
        raise Refused("money-service keeps no retirement of the old top-ups")
    if state.get("safeNow") is not True:
        raise Refused(f"money-service has work of old top-ups again: {json.dumps(state.get('drain'), sort_keys=True)}")
    certification = services.read("wallet", "/wallet/handover-comparisons").get("certification") or {}
    if certification.get("retirementId") != retirement_id:
        raise Refused(
            f"wallet-service certified its copy against {certification.get('retirementId')}, "
            f"money-service retired the old top-ups as {retirement_id}"
        )
    return {"retirementId": retirement_id, "finalComparisonId": certification.get("finalComparisonId")}


def expected_digests(pairs):
    expected = {}
    for pair in pairs:
        service, _, digest = pair.partition("=")
        if service not in SERVICES or not digest.startswith("sha256:"):
            raise Refused(f"{pair} is not <service>=sha256:<digest> of one of {', '.join(SERVICES)}")
        expected[service] = digest
    missing = [service for service in SERVICES if service not in expected]
    if missing:
        raise Refused(f"no image digest was given for {', '.join(missing)}")
    return expected


def read_json(file_name):
    try:
        with open(file_name, encoding="utf-8") as kept:
            return json.load(kept)
    except (OSError, ValueError) as unreadable:
        raise Refused(f"{file_name} cannot be read as JSON: {unreadable}") from unreadable


def staff_member(asked):
    if asked.staff:
        return {"X-JayPay-Staff": asked.staff}
    try:
        with open(asked.signed_in, encoding="utf-8") as kept:
            access = kept.read().strip()
    except OSError as unreadable:
        raise Refused(f"--signed-in {asked.signed_in} cannot be read: {unreadable}") from unreadable
    if access.startswith(("{", "[")):
        access = access_of_the_sign_in(asked.signed_in, access)
    if not access:
        raise Refused(f"--signed-in {asked.signed_in} is empty")
    return {"Authorization": f"Bearer {access}"}


def access_of_the_sign_in(file_name, text):
    try:
        answer = json.loads(text)
    except ValueError as unreadable:
        raise Refused(f"--signed-in {file_name} is neither an access nor the answer of a sign in: {unreadable}") from unreadable
    access = answer.get("access_token") if isinstance(answer, dict) else None
    if not isinstance(access, str) or not access.strip():
        raise Refused(f"--signed-in {file_name} is an answer of a sign in without access_token")
    return access.strip()


def main(argv, fetch=http_fetch, out=sys.stdout, err=sys.stderr):
    parser = argparse.ArgumentParser(description="Checks of the retirement of the old top-ups of money-service")
    parser.add_argument("mode", choices=("notices", "before-post", "before-removal"))
    named = parser.add_mutually_exclusive_group(required=True)
    named.add_argument("--staff", help="the staff member, sent to each service directly")
    named.add_argument("--signed-in", help="a file with the access of a signed-in staff member, sent through the gateway")
    parser.add_argument("--money")
    parser.add_argument("--wallet")
    parser.add_argument("--money-query")
    parser.add_argument("--pods", help="kubectl get pods -o json")
    parser.add_argument("--deployments", help="kubectl get deployments -o json")
    parser.add_argument("--image", action="append", default=[], help="<service>=sha256:<digest>")
    asked = parser.parse_args(argv)
    try:
        services = Services(fetch, asked.money, asked.wallet, asked.money_query, staff_member(asked))
        if asked.mode == "notices":
            found = check_notices(services)
        elif asked.mode == "before-post":
            if not asked.pods or not asked.deployments:
                raise Refused("before-post reads --pods and --deployments")
            expected = expected_digests(asked.image)
            found = check_before_post(services, read_json(asked.pods), read_json(asked.deployments), expected)
        else:
            found = check_before_removal(services)
    except Refused as refused:
        print(f"top-up-retirement {asked.mode}: {refused}", file=err)
        return 1
    print(json.dumps(found, sort_keys=True), file=out)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
