import re
from ipaddress import IPv4Address


SERVICE = "payment-service"
DIGEST = re.compile("sha256:[0-9a-f]{64}")


def require(condition):
    if not condition:
        raise ValueError


def stable(history, kind, start, end, now):
    require(set(history) == {"start", "end", "listing", "events"} and history["events"] == [])
    require(type(history["start"]) is int and type(history["end"]) is int)
    require(0 <= history["start"] <= start < end <= history["end"] <= now)
    listing = history["listing"]
    meta = listing["metadata"]
    version = meta["resourceVersion"]
    require(isinstance(version, str) and version.strip() and meta.get("continue", "") == "")
    remaining = meta.get("remainingItemCount", 0)
    require(type(remaining) is int and remaining == 0)
    require(listing["kind"] == kind and isinstance(listing["items"], list) and listing["items"])
    names = set()
    for item in listing["items"]:
        meta = item["metadata"]
        name = meta["name"]
        require(meta["namespace"] == "dev" and meta.get("deletionTimestamp") is None)
        require(isinstance(name, str) and name.strip() and name not in names)
        names.add(name)
        yield item


def endpoints(slices):
    addresses = {}
    for shard in slices:
        require(shard["metadata"]["labels"]["kubernetes.io/service-name"] == SERVICE)
        require(shard["addressType"] == "IPv4" and isinstance(shard["endpoints"], list))
        ports = shard["ports"]
        require(isinstance(ports, list) and len(ports) == 2)
        require(all(type(p["port"]) is int and p["protocol"] == "TCP" for p in ports))
        require({p["name"]: p["port"] for p in ports} == {"http": 8080, "management": 9080})
        for endpoint in shard["endpoints"]:
            ref, state = endpoint["targetRef"], endpoint["conditions"]
            require(ref["kind"] == "Pod" and ref["namespace"] == "dev")
            require(state["ready"] is True and state["serving"] is True and state["terminating"] is False)
            require(ref["uid"] not in addresses)
            addresses[ref["uid"]] = (ref["name"], endpoint["addresses"])
    return addresses


def verify_image(artifact, digest, image, running):
    name, index, platforms = artifact["name"], artifact["digest"], artifact["platforms"]
    require(artifact["image"] == SERVICE and re.fullmatch(r"[^@\s]+/jaypay-rs-payment-service", name))
    require(DIGEST.fullmatch(index) and isinstance(platforms, dict) and set(platforms) <= {"amd64", "arm64"})
    require(all(DIGEST.fullmatch(value) for value in platforms.values()))
    require(digest in platforms.values() and len(set(platforms.values()) | {index}) == len(platforms) + 1)
    require(re.fullmatch(re.escape(name) + r"(:[A-Za-z0-9_][A-Za-z0-9_.-]{0,127})?@" + index, image))
    require(running["imageID"] == name + "@" + digest)


def membership(data, now):
    report = data["observed"]["report"]
    start, end = report["start"], report["end"]
    addresses = endpoints(stable(data["slices"], "EndpointSliceList", start, end, now))
    artifacts = data["artifacts"]
    require(set(artifacts) == {"baseline", "candidate"})
    require(artifacts["baseline"]["digest"] != artifacts["candidate"]["digest"])
    cohorts = {data["expected"][key]["revision"]: key for key in artifacts}
    result = {}
    for pod in stable(data["pods"], "PodList", start, end, now):
        meta, status = pod["metadata"], pod["status"]
        uid, ip = meta["uid"], status["podIP"]
        require(isinstance(ip, str) and str(IPv4Address(ip)) == ip)
        require(addresses.pop(uid) == (meta["name"], [ip]))
        require(meta["labels"]["app.kubernetes.io/name"] == SERVICE and status["phase"] == "Running")
        require([c["status"] for c in status["conditions"] if c["type"] == "Ready"] == ["True"])
        container, = pod["spec"]["containers"]
        running, = status["containerStatuses"]
        require(container["name"] == running["name"] == SERVICE and running["ready"] is True)
        require(type(running["restartCount"]) is int and running["restartCount"] == 0)
        cohort = cohorts[meta["labels"]["pod-template-hash"]]
        side = data["expected"][cohort]
        verify_image(artifacts[cohort], side["digest"], container["image"], running)
        instance = ip + ":9080"
        require(instance not in result)
        result[instance] = uid, dict(**side, cohort=cohort, start=start, end=end)
    require(not addresses and {row["cohort"] for _, row in result.values()} == set(artifacts))
    return result
