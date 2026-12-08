#!/usr/bin/env python3
import json
import sys


def restarts(pods):
    found = []
    for pod in pods.get("items", []):
        status = pod.get("status", {})
        for container in status.get("initContainerStatuses", []) + status.get("containerStatuses", []):
            if container.get("restartCount", 0) > 0:
                found.append({
                    "namespace": pod["metadata"]["namespace"],
                    "pod": pod["metadata"]["name"],
                    "container": container["name"],
                    "count": container["restartCount"],
                    "last": container.get("lastState", {}).get("terminated", {}),
                })
    return sorted(found, key=lambda entry: (entry["namespace"], entry["pod"], entry["container"]))


def reason(last):
    if not last:
        return "the reason of the last exit is not kept"
    text = f"last exit {last.get('reason', 'unknown')}"
    if "exitCode" in last:
        text += f" with code {last['exitCode']}"
    if "signal" in last:
        text += f", signal {last['signal']}"
    if last.get("startedAt") and last.get("finishedAt"):
        text += f", ran from {last['startedAt']} to {last['finishedAt']}"
    return text


def line(entry):
    times = "once" if entry["count"] == 1 else f"{entry['count']} times"
    return f"{entry['namespace']} {entry['pod']} {entry['container']} restarted {times}, {reason(entry['last'])}"


def main():
    for entry in restarts(json.load(sys.stdin)):
        print(f"{entry['namespace']}\t{entry['pod']}\t{entry['container']}\t{line(entry)}")


if __name__ == "__main__":
    main()
