import json
import sys
from urllib.parse import urlsplit


def verdict(targets, port, namespace, expected):
    ours = [target for target in targets if target["labels"].get("job") == "jaypay" and target["labels"].get("namespace", "") == namespace]
    names = [target["labels"].get("service", target["scrapeUrl"]) for target in ours]
    down = sorted(f"{name} ({target['lastError'] or target['health']})" for name, target in zip(names, ours) if target["health"] != "up")
    elsewhere = sorted(target["scrapeUrl"] for target in ours if urlsplit(target["scrapeUrl"]).port != port)
    findings = {
        "down": down,
        "scraped elsewhere": elsewhere,
        "not scraped": sorted(set(expected) - set(names)),
        "not expected": sorted(set(names) - set(expected)),
        "scraped twice": sorted({name for name in names if names.count(name) > 1}),
    }
    said = f"{len(ours) - len(down)} of {len(ours)} targets up on port {port}, expected {len(expected)}"
    return not any(findings.values()), "".join([said, *(f", {what}: {', '.join(found)}" for what, found in findings.items() if found)])


def main(path, port, namespace, *expected):
    with open(path) as file:
        passed, said = verdict(json.load(file)["data"]["activeTargets"], int(port), namespace, expected)
    print(said)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
