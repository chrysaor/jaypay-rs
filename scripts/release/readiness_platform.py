import re

from dev_identity import require


LABEL = "app.kubernetes.io/name"


def workload(resources, name):
    spec = resources["StatefulSet", name]["spec"]
    pod = spec["template"]
    require(spec["serviceName"] == name and spec.get("replicas", 1) == 1
            and pod["metadata"]["labels"].get(LABEL) == name, name, "StatefulSet")
    claims = spec["volumeClaimTemplates"]
    require(len(claims) == 1 and claims[0]["metadata"]["name"] == "data"
            and claims[0]["metadata"]["labels"].get("jaypay.io/environment") == "dev", name, "data claim environment")
    containers = [item for item in pod["spec"]["containers"] if item["name"] == name]
    require(len(containers) == 1, name, "container")
    return containers[0]


def check_prometheus(config, container):
    retention = [arg for arg in container["args"] if arg.startswith("--storage.tsdb.retention")]
    require(retention == ["--storage.tsdb.retention.time=7d"], "prometheus", "retention")
    require(config["global"]["external_labels"] == {"environment": "dev"}, "prometheus", "environment")
    jobs = {job["job_name"]: job for job in config["scrape_configs"]}
    require(len(jobs) == len(config["scrape_configs"]), "prometheus", "duplicate scrape jobs")
    job = jobs["jaypay"]
    groups = job["static_configs"]
    require(len(groups) == 1 and groups[0]["labels"] == {"namespace": "dev"}
            and groups[0]["targets"] and not any(key.endswith("_sd_configs") for key in job)
            and all(re.fullmatch(r"[a-z0-9-]+\.dev\.svc\.cluster\.local:9080", target)
                    for target in groups[0]["targets"]), "prometheus", "Dev scrape targets")
    targets = [{"targets": ["alertmanager:9093"]}]
    require(config["alerting"]["alertmanagers"] == [{"static_configs": targets}]
            and jobs["alertmanager"] == {"job_name": "alertmanager", "static_configs": targets},
            "prometheus", "alertmanager destination")


def check_receiver(resources):
    name = "alertmanager"
    container = workload(resources, name)
    grafana = [entry.get("value") for entry in container["env"] if entry["name"] == "GRAFANA_URL"]
    require(len(grafana) == 1 and grafana[0] and grafana[0].strip(), name, "GRAFANA_URL")
    scratch = [mount for mount in container["volumeMounts"] if mount["mountPath"] == "/tmp"]
    volumes = resources["StatefulSet", name]["spec"]["template"]["spec"]["volumes"]
    require(len(scratch) == 1 and not scratch[0].get("readOnly")
            and any(volume["name"] == scratch[0]["name"] and "emptyDir" in volume for volume in volumes),
            name, "writable tmp volume")
    labels = {LABEL: name}
    require(container["ports"] == [{"name": "http", "containerPort": 9093}], name, "container port")
    service = resources["Service", name]["spec"]
    require(service["selector"] == labels and service["ports"] == [{"name": "http", "port": 9093, "targetPort": "http"}],
            name, "Service")
    policy = resources["NetworkPolicy", name]["spec"]
    require(policy["podSelector"] == {"matchLabels": labels} and policy["policyTypes"] == ["Ingress"]
            and len(policy["ingress"]) == 1, name, "NetworkPolicy selector")
    rule = policy["ingress"][0]
    peers = [{"podSelector": {"matchLabels": {LABEL: caller}}} for caller in ("prometheus", "grafana")]
    require(rule["ports"] == [{"port": "http"}] and peers[0] in rule["from"]
            and all(peer in peers for peer in rule["from"]), name, "NetworkPolicy from prometheus")


def check_platform(objects):
    try:
        resources = {}
        for item in objects:
            metadata = item["metadata"]
            key = item["kind"], metadata["name"]
            require(key not in resources and metadata.get("namespace", "platform") == "platform",
                    "platform", "unique resources in the platform namespace")
            resources[key] = item
        check_prometheus(resources["ConfigMap", "prometheus-files"]["data"]["prometheus.yml"],
                         workload(resources, "prometheus"))
        check_receiver(resources)
    except (KeyError, IndexError, TypeError, AttributeError):
        raise ValueError("Dev platform: check prometheus and alertmanager resources and NetworkPolicy") from None
