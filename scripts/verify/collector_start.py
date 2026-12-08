#!/usr/bin/env python3
import re

COLLECTOR = "otel-collector"
CONFIG_MAP = "otel-collector-files"
EXPORTERS = re.compile(r"^exporters:\n((?:(?: .*)?\n)*)", re.MULTILINE)
EXPORTER = re.compile(r"^  (\S+):\n((?:(?:    .*)?\n)*)", re.MULTILINE)
ENDPOINT = re.compile(r"^    endpoint: tcp://([^:/?\s]+):(\d+)", re.MULTILINE)
CREATES = re.compile(r"^    create_schema: true$", re.MULTILINE)


def stores_needed_at_start(config):
    section = EXPORTERS.search(config if config.endswith("\n") else config + "\n")
    stores = []
    for name, body in EXPORTER.findall(section.group(1) if section else ""):
        endpoint = ENDPOINT.search(body)
        if endpoint and CREATES.search(body):
            stores.append((name, endpoint.group(1), endpoint.group(2)))
    return stores


def problems(manifests):
    config = next((manifest["data"]["config.yaml"] for manifest in manifests
                   if manifest.get("kind") == "ConfigMap" and manifest["metadata"]["name"] == CONFIG_MAP), None)
    pod = next((manifest["spec"]["template"]["spec"] for manifest in manifests
                if manifest.get("kind") == "DaemonSet" and manifest["metadata"]["name"] == COLLECTOR), None)
    if config is None or pod is None:
        return []
    waits = [container.get("command", []) + container.get("args", []) for container in pod.get("initContainers", [])]
    return [f"{COLLECTOR}: no init container waits for {host}:{port}, so the Collector exits when it starts before the store of its exporter {name} answers"
            for name, host, port in stores_needed_at_start(config)
            if not any(host in words and port in words for words in waits)]
