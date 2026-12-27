import os
import re
import sys

RETENTION = "KAFKA_LOG_RETENTION_HOURS"
BROKERS = (
    os.path.join("infra", "docker", "compose.yaml"),
    os.path.join("deploy", "envs", "local", "dependency", "kafka.yaml"),
    os.path.join("deploy", "envs", "dev", "dependency", "kafka.yaml"),
    os.path.join("deploy", "envs", "prod", "dependency", "kafka.yaml"),
)
INBOXES = (
    (os.path.join("backend", "services", "money-query-service", "src", "lib.rs"), "KEEP_HANDLED_RECHARGES"),
    (os.path.join("backend", "services", "wallet-service", "src", "lib.rs"), "KEEP_HANDLED_MESSAGES"),
)


def retention_hours(text):
    found = re.search(r"^\s*" + RETENTION + r":\s*\"?(\d+)\"?\s*$", text, re.M)
    return int(found.group(1)) if found else None


def kept_seconds(text, name):
    found = re.search(r"const " + name + r": Duration = Duration::from_secs\(([0-9 *]+)\);", text)
    if not found:
        return None
    seconds = 1
    for factor in found.group(1).split("*"):
        seconds *= int(factor)
    return seconds


def read(root, path):
    with open(os.path.join(root, path), encoding="utf-8") as handle:
        return handle.read()


def problems(root):
    found = []
    longest = None
    for path in BROKERS:
        hours = retention_hours(read(root, path))
        if hours is None:
            found.append(f"{path} does not set {RETENTION}, so the broker keeps a record for a time no file names")
            continue
        longest = hours if longest is None else max(longest, hours)
    for path, name in INBOXES:
        seconds = kept_seconds(read(root, path), name)
        if seconds is None:
            found.append(f"{path} has no constant {name} in whole seconds")
        elif longest is not None and longest * 3600 >= seconds:
            found.append(
                f"{name} of {path} keeps a handled message {seconds} seconds, and a broker keeps a record "
                f"{longest} hours, so a record can come again after its message was forgotten"
            )
    return found


if __name__ == "__main__":
    failures = problems(sys.argv[1] if len(sys.argv) > 1 else ".")
    for failure in failures:
        print(f"kept-periods: {failure}")
    sys.exit(1 if failures else 0)
