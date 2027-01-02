#!/usr/bin/env python3
import glob
import hashlib
import json
import os
import re
import subprocess
import sys

import admission_policy
import attestation_policy
import alert_rules
import collector_start
import compose_identity
import database_connections
import image_scan
import network_policy
import payouts_by_batch
import scheduled_jobs
import service_images
from workload import WITH_PODS, pod_template

SECRET_REFERENCE = re.compile(r"^\$\{([A-Z][A-Z0-9_]*)(?::\?|\}$)")
QUANTITY = re.compile(r"^(\d+)([a-zA-Z]*)$")
PASSWORD_LIST = re.compile(r"passwordBlacklist\(([^)]*)\)")
PASSWORD_LIST_LINES = 10000
IDENTITY_HEADERS = ("X-JayPay-Staff", "X-JayPay-Service", "X-JayPay-Staff-Auth-Time")
SIGN_IN_CLAIM, SIGN_IN_HEADER, STAFF_GROUPS_HEADER = "auth_time", "X-JayPay-Staff-Auth-Time", "X-JayPay-Staff-Groups"
SITE_URLS = {"CUSTOMER_SITE_URL": "web", "KC_HOSTNAME": "admin", "PARTNER_SITE_URL": "partner", "SETTLEMENT_SITE_URL": "settlement"}
SHOP_URLS = {"JAYPAY_SITE_URL": "web", "SHOP_URL": "shop"}
ENVIRONMENT_VARIABLE = {"name": "env", "multi": False, "includeAll": True, "allValue": ".*"}
ENVIRONMENT_FILTERS = {
    "prometheus": 'namespace=~"$env"',
    "grafana-clickhouse-datasource": "match(ResourceAttributes['deployment.environment.name'], '^($env)$')",
}
UNITS = {"": 1, "b": 1, "k": 1024, "m": 1024**2, "g": 1024**3, "Ki": 1024, "Mi": 1024**2, "Gi": 1024**3}


COMPOSE_ENVS = ("local", "platform")
JOBS = "-jobs"
PLATFORMS = {"local": "platform", "dev": "platform-dev", "prod": "platform-prod"}
RETENTION = {"local": "3d", "dev": "7d", "prod": "35d"}
DEMO_SHOP = {"frontend-shop", "shop-server"}
DEMO_SHOP_LISTENER = "shop"
DEMO_SHOP_NAMES = DEMO_SHOP | {DEMO_SHOP_LISTENER, "shop-site"}
DEMO_SHOP_SECRET_KEY = "SHOP_JAYPAY_API_KEY"
ENVS_WITHOUT_DEMO_SHOP = ("prod",)
AUTHORITY_DIR = "/etc/jaypay/authority"
DOCKER_LOGS = "/var/lib/docker/containers"
COLLECTOR_PLACE = "/var/lib/otelcol"


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def compose_services(docker_dir):
    result = subprocess.run(
        ["docker", "compose", "config", "--no-interpolate", "--format", "json"],
        cwd=docker_dir, capture_output=True, text=True,
    )
    if result.returncode != 0:
        sys.exit(f"docker compose config failed:\n{result.stderr}")
    return json.loads(result.stdout)["services"]


def kept_paths(service):
    return {volume.get("target") for volume in service.get("volumes") or [] if volume.get("type") == "volume"}


def reads_docker_logs(service):
    binds = [(volume.get("source"), volume.get("read_only")) for volume in service.get("volumes") or [] if volume.get("type") != "volume"]
    return binds == [(DOCKER_LOGS, True)] and kept_paths(service) == {COLLECTOR_PLACE}


def to_bytes(quantity):
    match = QUANTITY.match(str(quantity))
    return int(match.group(1)) * UNITS[match.group(2)] if match and match.group(2) in UNITS else None


def workloads(root, services):
    backend = service_images.load(root)
    by_image = {image: name for name, image in backend.items()}
    for name, service in sorted(services.items()):
        if name in backend or name == by_image.get(service.get("image"), "") + JOBS or (
            name.startswith("frontend-") and os.path.isdir(os.path.join(root, "frontend", "apps", name[9:]))
        ):
            yield name, service


def rendered_pods(manifests_path, kind):
    pods = {}
    for line in read(manifests_path).splitlines():
        manifest = json.loads(line)
        if manifest.get("kind") == kind:
            pods[manifest["metadata"]["name"]] = pod_template(manifest)["spec"]
    return pods


def rendered_jobs(manifests_path):
    jobs = {}
    for line in read(manifests_path).splitlines():
        manifest = json.loads(line)
        if manifest.get("kind") == "Job":
            template = manifest["spec"]["template"]
            jobs[template["metadata"]["labels"]["app.kubernetes.io/name"]] = template["spec"]
    return jobs


def credentials_of_migrations_in_deployments(manifests_path):
    manifests = [json.loads(line) for line in read(manifests_path).splitlines()]
    keys_of_jobs = {}
    for manifest in manifests:
        if manifest.get("kind") == "Job" and manifest["metadata"].get("labels", {}).get("app.kubernetes.io/component") == "migration":
            service = manifest["metadata"]["labels"]["app.kubernetes.io/name"]
            keys_of_jobs.setdefault(service, set()).update(secret_keys_of(manifest["spec"]["template"]["spec"]))
    problems = []
    for manifest in manifests:
        name = manifest["metadata"].get("name") if manifest.get("kind") == "Deployment" else None
        for key in sorted(secret_keys_of(manifest["spec"]["template"]["spec"]) & keys_of_jobs.get(name, set()) if name else []):
            problems.append(f"{name}: the Deployment reads the Secret key {key}, which only its migration Jobs may read")
    return problems


def secret_keys_of(pod):
    return {entry["valueFrom"]["secretKeyRef"]["key"] for container in pod.get("containers") or [] for entry in container.get("env") or []
            if "secretKeyRef" in (entry.get("valueFrom") or {})}


def pods_blind_to_their_files(manifests_path):
    problems = []
    for line in read(manifests_path).splitlines():
        manifest = json.loads(line)
        if manifest.get("kind") not in ("Deployment", "StatefulSet", "DaemonSet"):
            continue
        template = manifest["spec"]["template"]
        mounted = [volume["configMap"]["name"] for volume in template["spec"].get("volumes", []) if "configMap" in volume]
        if mounted and not template["metadata"].get("annotations", {}).get("checksum/files"):
            problems.append(f"{manifest['metadata']['name']}: mounts the ConfigMap {mounted[0]} without a checksum/files annotation on its pods, so a changed file would not restart them")
    return problems


def volumes_their_pods_cannot_write(manifests_path):
    problems = []
    for line in read(manifests_path).splitlines():
        manifest = json.loads(line)
        if manifest.get("kind") != "StatefulSet" or not manifest["spec"].get("volumeClaimTemplates"):
            continue
        context = manifest["spec"]["template"]["spec"].get("securityContext") or {}
        if context.get("fsGroup") is None or context.get("fsGroup") != context.get("runAsGroup"):
            problems.append(f"{manifest['metadata']['name']}: claims a volume and its pods set fsGroup {context.get('fsGroup')}, not their group {context.get('runAsGroup')}, so they could not write to a volume that root owns, as on EKS")
    return problems


def rendered_containers(manifests_path, kind):
    return {name: pod["containers"][0] for name, pod in rendered_pods(manifests_path, kind).items()}


def compose_hardening(services):
    problems = []
    for name, service in sorted(services.items()):
        for port in service.get("ports") or []:
            if port.get("host_ip") != "127.0.0.1":
                problems.append(f"{name}: compose.yaml publishes port {port.get('published')} on {port.get('host_ip') or 'every address'}, bind it to 127.0.0.1")
        if service.get("cap_drop") != ["ALL"]:
            problems.append(f"{name}: compose.yaml must drop every capability with cap_drop: [ALL]")
        if "no-new-privileges:true" not in (service.get("security_opt") or []):
            problems.append(f"{name}: compose.yaml must set security_opt no-new-privileges:true")
        if service.get("restart") != "no" and not re.fullmatch(r"[1-9][0-9]*:[1-9][0-9]*", str(service.get("user") or "")) \
                and not (service.get("user") == "0:0" and service.get("read_only") and reads_docker_logs(service)):
            problems.append(f"{name}: compose.yaml runs it as {service.get('user') or 'the image user'}, set a numeric user:group where neither is root")
    return problems


def compare_security(name, service, pod):
    container = pod["containers"][0]
    context = {**(pod.get("securityContext") or {}), **(container.get("securityContext") or {})}
    problems = []
    user = f"{context.get('runAsUser')}:{context.get('runAsGroup')}"
    if user != service.get("user") and not reads_docker_logs(service):
        problems.append(f"{name}: deploy/envs/local runs it as {user}, compose.yaml as {service.get('user')}")
    if context.get("runAsNonRoot") is not True:
        problems.append(f"{name}: deploy/envs/local does not set runAsNonRoot")
    if (context.get("seccompProfile") or {}).get("type") != "RuntimeDefault":
        problems.append(f"{name}: deploy/envs/local does not set seccompProfile RuntimeDefault")
    if context.get("allowPrivilegeEscalation") is not False:
        problems.append(f"{name}: deploy/envs/local does not set allowPrivilegeEscalation: false")
    if (context.get("capabilities") or {}).get("drop") != ["ALL"]:
        problems.append(f"{name}: deploy/envs/local does not drop every capability")
    if bool(context.get("readOnlyRootFilesystem")) != bool(service.get("read_only")):
        problems.append(f"{name}: readOnlyRootFilesystem is {bool(context.get('readOnlyRootFilesystem'))} in deploy/envs/local, read_only is {bool(service.get('read_only'))} in compose.yaml")
    empty_dirs = {volume["name"] for volume in pod.get("volumes") or [] if "emptyDir" in volume}
    scratch = {mount["mountPath"] for mount in container.get("volumeMounts") or [] if mount["name"] in empty_dirs}
    tmpfs = {entry.split(":", 1)[0] for entry in service.get("tmpfs") or []}
    if reads_docker_logs(service):
        tmpfs |= kept_paths(service)
    if service.get("shm_size"):
        tmpfs.add("/dev/shm")
    if scratch != tmpfs:
        problems.append(f"{name}: deploy/envs/local mounts emptyDir volumes at {sorted(scratch)}, compose.yaml tmpfs at {sorted(tmpfs)}")
    return problems


def compose_image(service):
    working_tree = image_scan.working_tree_image(service)
    if working_tree:
        return working_tree
    build = service.get("build")
    if not build:
        return service.get("image")
    stages = re.findall(r"^FROM\s+(\S+)", read(os.path.join(build["context"], build.get("dockerfile", "Dockerfile"))), re.MULTILINE)
    return stages[-1] if stages else None


def compare_dependency(name, service, container):
    problems = []
    if service is None:
        return [f"{name}: deploy/envs/local runs the dependency {name} but compose.yaml does not"]
    image = compose_image(service)
    if container.get("image") != image:
        problems.append(f"{name}: image {container.get('image')} differs from {image} in compose.yaml, run make dependency-images")
    limit = container.get("resources", {}).get("limits", {}).get("memory")
    if to_bytes(limit) != to_bytes(service.get("mem_limit")):
        problems.append(f"{name}: memory limit {limit} differs from mem_limit {service.get('mem_limit')} in compose.yaml")
    return problems


def write_dependency_images(root):
    services = compose_services(os.path.join(root, "infra", "docker"))
    for path in sorted(glob.glob(os.path.join(root, "deploy", "envs", "*", "dependency", "*.yaml"))):
        name = os.path.splitext(os.path.basename(path))[0]
        image = compose_image(services[name]) if name in services else None
        text = read(path)
        written = re.sub(r"^image: \S+$", f"image: {image}", text, count=1, flags=re.MULTILINE) if image else text
        if written != text:
            with open(path, "w") as file:
                file.write(written)
            print(f"wrote {os.path.relpath(path, root)}")


def loaded_by_k8s_up(root, env):
    path = os.path.join(root, "deploy", "envs", env, "gitops.yaml")
    return os.path.isfile(path) and re.search(r"^repoURL: *file://", read(path), re.M) is not None


def unpulled_images(root, rendered_dir):
    problems = []
    for file_name in sorted(os.listdir(rendered_dir)):
        env, extension = os.path.splitext(file_name)
        if extension != ".json" or loaded_by_k8s_up(root, "platform" if env in PLATFORMS.values() else env):
            continue
        for kind in WITH_PODS:
            for name, container in sorted(rendered_containers(os.path.join(rendered_dir, file_name), kind).items()):
                if container.get("imagePullPolicy") == "Never":
                    problems.append(f"{env}: {name} uses imagePullPolicy Never, which only an environment that Argo CD reads from the local mirror may use")
    return problems


def authorities_named_and_not_mounted(rendered_dir):
    problems = []
    for file_name in sorted(os.listdir(rendered_dir)):
        env, extension = os.path.splitext(file_name)
        if extension != ".json":
            continue
        for line in read(os.path.join(rendered_dir, file_name)).splitlines():
            manifest = json.loads(line)
            if manifest.get("kind") not in WITH_PODS:
                continue
            for container in pod_template(manifest)["spec"]["containers"]:
                mounted = any(mount["mountPath"] == AUTHORITY_DIR for mount in container.get("volumeMounts") or [])
                for variable in container.get("env") or []:
                    if f"{AUTHORITY_DIR}/" in (variable.get("value") or "") and not mounted:
                        problems.append(f"{env}: {container['name']} names {AUTHORITY_DIR} in {variable['name']} but mounts no certificate authority, its values set no authority")
    return problems


def rendered_secrets(root, rendered_dir):
    problems = []
    for env in (*PLATFORMS, *PLATFORMS.values()):
        for line in read(os.path.join(rendered_dir, f"{env}.json")).splitlines():
            manifest = json.loads(line)
            if manifest.get("kind") == "Secret":
                problems.append(f"{env}: renders the Secret {manifest['metadata']['name']}, but Secrets come from outside deploy/envs")
    return problems


def bootstrap_selectors(rendered_dir):
    problems = []
    revision = "a" * 40
    for env in ("dev", "platform", "prod"):
        objects = network_policy.load(os.path.join(rendered_dir, "config", f"bootstrap-{env}.json"))
        sets = [m["spec"] for m in objects if m["kind"] == "ApplicationSet"]
        valid = False
        if len(sets) == 1 and len(sets[0]["generators"]) == 1:
            generators = sets[0]["generators"][0].get("matrix", {}).get("generators", [])
            sources = sets[0]["template"]["spec"].get("sources", [])
            paths = [f"{env}/charts.yaml", f"{env}/admission-policy/pods.yaml"]
            valid = (len(generators) == 2 and len(sources) == 2 and
                     sources[1].get("targetRevision") == revision and sources[1].get("ref") == "values" and
                     all(set(item) == {"git"} and item["git"].get("revision") == revision and
                         item["git"].get("files") == [{"path": path}] and not item["git"].get("directories")
                         for item, path in zip(generators, paths)))
        if not valid:
            problems.append(f"{env}: bootstrap must select only native policies at the pinned commit")
    return problems


def gitops_boundaries(root, rendered_dir):
    problems = []
    inputs = {entry["group"]: entry["values"] for entry in
              network_policy.load(os.path.join(rendered_dir, "config", "gitops-inputs.json"))}
    groups = sorted(os.listdir(os.path.join(root, "deploy", "envs"))) + ["ci"]
    for group in groups:
        values = inputs[group]
        env = values["environment"] if group == "ci" else group
        namespace = values["namespace"]
        destination = {"server": "https://kubernetes.default.svc", "namespace": namespace}
        external = group == "ci"
        repos = [values["chartRepoURL"], values["environmentRepoURL"]] if external else [values["repoURL"]]
        manifests = network_policy.load(os.path.join(rendered_dir, f"{group}.json"))
        projects = [m for m in manifests if m.get("kind") == "AppProject"]
        sets = [m for m in manifests if m.get("kind") == "ApplicationSet"]
        if len(projects) != 1 or len(sets) != 1 or any(
            m["metadata"].get("namespace") != "argocd" or m["metadata"]["name"] != env for m in projects + sets
        ):
            problems.append(f"{group}: expected one AppProject and ApplicationSet named {env} in argocd")
            continue
        project = projects[0]["spec"]
        if sorted(project.get("sourceRepos") or []) != sorted(repos) or any("*" in repo for repo in repos):
            problems.append(f"{group}: AppProject {env} must allow only the configured repositories")
        if project.get("destinations") != [destination] or namespace in ("argocd", "*"):
            problems.append(f"{group}: AppProject {env} must allow only the configured workload namespace")
        spec = sets[0]["spec"]
        if external and spec.get("syncPolicy") != {"applicationsSync": "create-update"}:
            problems.append(f"{group}: ApplicationSet {env} must retain Applications when generator inputs disappear")
        if not external and "syncPolicy" in spec:
            problems.append(f"{group}: the local mirror must still remove Applications")
        generators = spec["generators"]
        if external:
            matrix = generators[0].get("matrix", {}) if len(generators) == 1 else {}
            if set(matrix) != {"generators"} or set(generators[0]) != {"matrix"}:
                problems.append(f"{group}: ApplicationSet {env} must use the checked template")
                continue
            generators = matrix["generators"]
        git = [generator.get("git", {}) for generator in generators]
        if "templatePatch" in spec or any(
            set(generator) != {"git"} or "template" in generator["git"] for generator in generators
        ):
            problems.append(f"{group}: ApplicationSet {env} must use the checked template")
        paths = [f"{env}/charts.yaml", f"{env}/*/*.yaml"] if external else [f"deploy/envs/{env}/*/*.yaml"]
        revision = values["environmentRevision"] if external else values["revision"]
        if (len(git) != len(paths) or any(
            entry.get("repoURL") != repos[-1] or entry.get("revision") != revision
            or entry.get("files") != [{"path": pattern}] or entry.get("directories")
            for entry, pattern in zip(git, paths)
        )):
            problems.append(f"{group}: ApplicationSet {env} must discover files in the configured repository")
        template = spec["template"]["spec"]
        if template.get("project") != env or template.get("destination") != destination:
            problems.append(f"{group}: ApplicationSet {env} must target only the configured namespace through its project")
        sources = template.get("sources") or []
        if "source" in template:
            sources = [template["source"], *sources]
        if [source.get("repoURL") for source in sources] != repos or external == ("source" in template):
            problems.append(f"{group}: ApplicationSet {env} must read the configured repositories in order")
    return problems


def repo_server_mount(rendered_dir):
    for line in read(os.path.join(rendered_dir, "argocd.json")).splitlines():
        manifest = json.loads(line)
        if manifest.get("kind") == "Deployment" and manifest["metadata"]["name"] == "argocd-repo-server":
            volumes = {volume["name"] for volume in manifest["spec"]["template"]["spec"].get("volumes", [])}
            mounts = {mount["name"] for mount in manifest["spec"]["template"]["spec"]["containers"][0].get("volumeMounts", [])}
            if "jaypay-git" in volumes & mounts:
                return []
    return ["argocd: argocd-repo-server does not mount jaypay-git, the repository that deploy/envs/local/gitops.yaml points at"]


def rollout_scrape(rendered_dir):
    problems = []
    for env in (*PLATFORMS, *PLATFORMS.values()):
        manifests = network_policy.load(os.path.join(rendered_dir, env + ".json"))
        services = {item["metadata"]["name"]: item["spec"] for item in manifests if item["kind"] == "Service"}
        metrics = services.get("payment-service-metrics")
        if env != "dev":
            if metrics is not None:
                problems.append(f"{env}: only dev may expose payment-service-metrics")
            continue
        if (not metrics or metrics.get("clusterIP") != "None" or metrics.get("publishNotReadyAddresses")
                or metrics.get("selector") != services["payment-service"]["selector"]
                or metrics.get("ports") != [{"name": "management", "port": 9080, "targetPort": "management"}]):
            problems.append("dev: payment-service-metrics must select the ready payment pods on management alone")

    return problems


def scoped_targets(job, env, names):
    groups = job.get("static_configs", [])
    if len(groups) != 1 or groups[0].get("labels") != {"namespace": env}:
        return False
    expected = sorted(f"{name}.{env}.svc.cluster.local:9080" for name in names)
    return sorted(groups[0].get("targets", [])) == expected and not any(key.endswith("_sd_configs") for key in job)


def prometheus_scope(env, names, data, pod, files):
    problems = []
    args = pod["spec"]["containers"][0].get("args", [])
    if [arg for arg in args if arg.startswith("--storage.tsdb.retention")] != [f"--storage.tsdb.retention.time={RETENTION[env]}"]:
        problems.append(f"prometheus: expected {RETENTION[env]} retention")
    digest = hashlib.sha256((data["prometheus.yml"] + "\n" + data["alerts.yml"]).encode()).hexdigest()
    if pod["metadata"].get("annotations", {}).get("checksum/files") != digest:
        problems.append("prometheus: checksum/files must cover the rendered scrape configuration and rules")
    config = files["prometheus-files"]["prometheus.yml"]
    if config["global"].get("scrape_interval") != "10s" or config["global"].get("evaluation_interval") != "30s":
        problems.append("prometheus: the rollout rules need a 10s scrape interval and a 30s evaluation interval")
    if config["global"].get("external_labels") != {"environment": env}:
        problems.append("prometheus: alerts must carry the selected environment")
    jobs = config["scrape_configs"]
    expected = ["alertmanager", "gateway", "jaypay"] + (["jaypay-rollout"] if env == "dev" else [])
    if sorted(job["job_name"] for job in jobs) != expected:
        return problems + ["prometheus: unexpected or missing scrape job"]
    by_name = {job["job_name"]: job for job in jobs}
    job = by_name["jaypay"]
    if not scoped_targets(job, env, names) or job.get("relabel_configs") != [
        {"source_labels": ["__address__"], "regex": "([^.:]+)[.:].*", "target_label": "service"}
    ]:
        problems.append("prometheus: expected only the matching environment's service targets and labels")
    if by_name["gateway"] != {
        "job_name": "gateway", "metrics_path": "/stats/prometheus",
        "dns_sd_configs": [{"names": ["gateway-metrics.envoy-gateway-system.svc.cluster.local"], "type": "A", "port": 19001}],
        "metric_relabel_configs": [{"source_labels": ["__name__"], "regex": "envoy_cluster_ratelimit_.*", "action": "keep"}],
    }:
        problems.append("prometheus: expected the gateway metrics service of this cluster")
    alerts = [{"targets": ["alertmanager:9093"]}]
    if (by_name["alertmanager"] != {"job_name": "alertmanager", "static_configs": alerts}
            or config.get("alerting", {}).get("alertmanagers") != [{"static_configs": alerts}]):
        problems.append("prometheus: expected only this cluster's Alertmanager")
    rules = files["prometheus-files"]["alerts.yml"]["groups"]
    if sum(group.get("name") == "rollout-http-shadow" for group in rules) != int(env == "dev"):
        problems.append("prometheus: only dev must evaluate the rollout rules")
    if env != "dev":
        return problems
    rollout = [job for job in jobs if job["job_name"] == "jaypay-rollout"]
    if rollout != [{
        "job_name": "jaypay-rollout",
        "metrics_path": "/metrics",
        "dns_sd_configs": [{"names": ["payment-service-metrics.dev.svc.cluster.local"],
                            "type": "A", "port": 9080, "refresh_interval": "15s"}],
        "relabel_configs": [{"target_label": "namespace", "replacement": "dev"},
                            {"target_label": "service", "replacement": "payment-service"}],
        "metric_relabel_configs": [
            {"source_labels": ["__name__"], "regex": "http_server_requests_seconds_(count|sum|bucket)", "action": "keep"},
            {"source_labels": ["__name__"], "regex": "(.+)", "target_label": "__name__", "replacement": "rollout_${1}"},
        ],
    }]:
        problems.append("prometheus: discover only Dev payment pods and isolate the rollout histogram")
    return problems


def platform_scope(root, rendered_dir):
    problems = []
    names = set(service_images.built(root))
    services = {name for name in names if name.endswith("-service")}
    selector = read(os.path.join(root, "deploy", "envoy-gateway", "local", "gateway-metrics.yaml"))
    if not re.search(r"^    gateway.envoyproxy.io/owning-gateway-namespace: local$", selector, re.M):
        problems.append("gateway-metrics must select only the local gateway namespace before installation")
    for env, variant in [*PLATFORMS.items(), ("dev", "platform-external")]:
        manifests = network_policy.load(os.path.join(rendered_dir, variant + ".json"))
        sets = [m["spec"] for m in manifests if m["kind"] == "ApplicationSet"]
        if len(sets) != 1:
            problems.append(f"{variant}: expected one platform ApplicationSet")
            continue
        expected = {"applicationsSync": "create-update"} if variant == "platform-external" else None
        if sets[0].get("syncPolicy") != expected:
            problems.append(f"{variant}: unexpected platform ApplicationSet deletion policy")
        template = sets[0]["template"]["spec"]
        source = template.get("sources", [{}])[0] if variant == "platform-external" else template.get("source", {})
        if source.get("helm", {}).get("parameters") != [{"name": "clusterEnvironment", "value": env, "forceString": True}]:
            problems.append(f"{variant}: the platform ApplicationSet must pin clusterEnvironment to {env}")
        if variant == "platform-external":
            continue
        files = network_policy.config_files(os.path.join(rendered_dir, "config", variant + ".json"))
        config = {m["metadata"]["name"]: m["data"] for m in manifests if m["kind"] == "ConfigMap"}
        stores = {m["metadata"]["name"]: m["spec"] for m in manifests if m["kind"] == "StatefulSet"}
        for name in ("prometheus", "grafana", "alertmanager", "clickhouse"):
            claims = stores.get(name, {}).get("volumeClaimTemplates", [])
            if len(claims) != 1 or claims[0]["metadata"].get("labels", {}).get("jaypay.io/environment") != env:
                problems.append(f"{variant}: {name} must label its data volume for {env}")
        ran = rendered_pods(os.path.join(rendered_dir, env + ".json"), "Deployment")
        scraped = services | {name + JOBS for name in services if name + JOBS in ran}
        problems += [f"{variant}: {p}" for p in prometheus_scope(env, scraped, config["prometheus-files"], stores["prometheus"]["template"], files)]
        if variant == "platform-dev":
            groups = files["prometheus-files"]["alerts.yml"]["groups"]
            problems += alert_rules.render_problems(read(os.path.join(root, alert_rules.RULES)), groups)
        receivers = files["otel-collector-files"]["config.yaml"]["receivers"]
        paths = sorted(f"/var/log/pods/{env}_*/{name}/*.log" for name in names)
        components = sorted(f"/var/log/pods/{ns}_*/*/*.log" for ns in (env, "platform", "envoy-gateway-system"))
        if (sorted(receivers["file_log"]["include"]) != paths or sorted(receivers["file_log/components"]["include"]) != components):
            problems.append(f"{variant}: collector log paths must stay in the selected namespaces")
        sources = files["grafana-files"]["datasources.yaml"]["datasources"]
        locations = {src["uid"]: src.get("url") or src.get("jsonData", {}).get("host") for src in sources}
        if len(sources) != 3 or locations != {"prometheus": "http://prometheus:9090", "alertmanager": "http://alertmanager:9093", "clickhouse": "clickhouse"}:
            problems.append(f"{variant}: Grafana must use only the three local data sources")
        for path in glob.glob(os.path.join(root, "infra", "docker", "grafana", "dashboards", "*.json")):
            name = os.path.basename(path)
            if config["grafana-files"].get(name, "").strip() != read(path).strip():
                problems.append(f"{variant}: Grafana must provision the checked dashboard {name}")
    return problems


def trace_identity(root, rendered_dir):
    problems = []
    for environment in ("local", "dev", "prod"):
        containers = rendered_containers(os.path.join(rendered_dir, environment + ".json"), "Deployment")
        services = [os.path.basename(path)[:-5] for path in glob.glob(os.path.join(root, "deploy", "envs", environment, "service", "*.yaml"))]
        for name in services + [name + JOBS for name in services if name + JOBS in containers]:
            entries = containers.get(name, {}).get("env", [])
            actual = [item for item in entries if item["name"] in ("POD_UID", "POD_DEPLOYMENT", "POD_REVISION", "OTEL_RESOURCE_ATTRIBUTES")]
            expected = [
                {"name": "POD_UID", "valueFrom": {"fieldRef": {"fieldPath": "metadata.uid"}}},
                {"name": "POD_DEPLOYMENT", "valueFrom": {"fieldRef": {"fieldPath": "metadata.labels['app.kubernetes.io/name']"}}},
                {"name": "POD_REVISION", "valueFrom": {"fieldRef": {"fieldPath": "metadata.labels['pod-template-hash']"}}},
                {"name": "OTEL_RESOURCE_ATTRIBUTES", "value": (
                    f"deployment.environment.name={environment},k8s.namespace.name={environment},k8s.deployment.name=$(POD_DEPLOYMENT),"
                    "k8s.pod.uid=$(POD_UID),service.instance.id=$(POD_UID),k8s.pod.label.pod-template-hash=$(POD_REVISION)"
                )},
            ]
            if actual != expected:
                problems.append(f"{environment}/{name}: trace identity must use the pod UID and revision before resource attributes")
    return problems


def cluster_api_tokens(pod):
    return sorted(
        volume["name"]
        for volume in pod.get("volumes") or []
        for source in (volume.get("projected") or {}).get("sources") or []
        if "serviceAccountToken" in source and not source["serviceAccountToken"].get("audience")
    )


def takes_requests(pod):
    return any(port.get("name") == "http" for container in pod["containers"] for port in container.get("ports") or [])


def tokens_without_a_caller_to_check(rendered_dir):
    problems = []
    for environment in ("local", "dev", "prod"):
        for name, pod in sorted(rendered_pods(os.path.join(rendered_dir, environment + ".json"), "Deployment").items()):
            if takes_requests(pod):
                continue
            if pod.get("automountServiceAccountToken") is not False:
                problems.append(f"{environment}/{name}: takes no request and mounts the token of its service account for the Kubernetes API")
            for volume in cluster_api_tokens(pod):
                problems.append(f"{environment}/{name}: takes no request, so it checks no caller, and the volume {volume} gives it a token for the Kubernetes API")
    return problems


def compare(name, service, container, secret_keys, trace_fields=False):
    problems = []
    compose_env = service.get("environment") or {}
    deployed_env = {}
    for entry in container.get("env") or []:
        if entry["name"] in deployed_env:
            problems.append(f"{name}: deploy/envs/local sets {entry['name']} twice")
        deployed_env[entry["name"]] = entry

    expected = set(compose_env)
    if trace_fields:
        expected.update(("POD_UID", "POD_DEPLOYMENT", "POD_REVISION"))
    for key in sorted(expected - set(deployed_env)):
        problems.append(f"{name}: compose.yaml passes {key} but deploy/envs/local does not")
    for key in sorted(set(deployed_env) - expected):
        problems.append(f"{name}: deploy/envs/local passes {key} but compose.yaml does not")

    for key, entry in sorted(deployed_env.items()):
        reference = SECRET_REFERENCE.match(compose_env.get(key, ""))
        secret_key = entry.get("valueFrom", {}).get("secretKeyRef", {}).get("key")
        if reference and secret_key != reference.group(1):
            problems.append(f"{name}: {key} must come from the Secret key {reference.group(1)}")
        elif not reference and secret_key:
            problems.append(f"{name}: {key} comes from the Secret but compose.yaml sets it in plain text")
        if secret_key and secret_key not in secret_keys:
            problems.append(f"{name}: {key} reads the Secret key {secret_key}, which infra/docker/.env.example does not have")

    limit = container.get("resources", {}).get("limits", {}).get("memory")
    if to_bytes(limit) != to_bytes(service.get("mem_limit")):
        problems.append(f"{name}: memory limit {limit} differs from mem_limit {service.get('mem_limit')} in compose.yaml")
    return problems


def shared_memory_of(pod):
    memory = {volume["name"]: volume["emptyDir"].get("sizeLimit") for volume in pod.get("volumes") or [] if (volume.get("emptyDir") or {}).get("medium") == "Memory"}
    return next((memory[mount["name"]] for mount in pod["containers"][0].get("volumeMounts") or [] if mount["mountPath"] == "/dev/shm" and mount["name"] in memory), None)


def shared_memory_of_postgres(services, rendered):
    problems = []
    wanted = (services.get("postgres") or {}).get("shm_size")
    if to_bytes(wanted) is None:
        problems.append("postgres: compose.yaml sets no shm_size, so parallel queries share the 64 MiB of /dev/shm that a container starts with")
    for path in rendered:
        pod = rendered_pods(path, "StatefulSet").get("postgres")
        if pod is None:
            continue
        label = os.path.basename(path).removesuffix(".json")
        size = shared_memory_of(pod)
        if to_bytes(size) is None:
            problems.append(f"{label}/postgres: mounts no memory volume with a sizeLimit at /dev/shm, so parallel queries share the 64 MiB that a container starts with")
        elif to_bytes(size) != to_bytes(wanted):
            problems.append(f"{label}/postgres: /dev/shm holds {size}, shm_size is {wanted} in compose.yaml")
        else:
            limit = pod["containers"][0].get("resources", {}).get("limits", {}).get("memory")
            if to_bytes(limit) is None or to_bytes(size) * 2 > to_bytes(limit):
                problems.append(f"{label}/postgres: /dev/shm may hold {size}, which counts against the memory limit {limit}, keep it at half of the limit or less")
    return problems


def network_policies(root, rendered_dir, write):
    problems, outputs = [], {}
    callers = json.loads(read(os.path.join(root, "backend", "libs", "common", "callers.json")))
    for scope in sorted(os.listdir(os.path.join(root, "deploy", "envs"))):
        if scope == "platform":
            continue
        if scope not in PLATFORMS:
            problems.append(f"{scope}: no platform check for this environment")
            continue
        graph = []
        for env, variant in ((scope, scope), ("platform", PLATFORMS[scope])):
            manifests = network_policy.load(os.path.join(rendered_dir, f"{variant}.json"))
            config = network_policy.config_files(os.path.join(rendered_dir, "config", f"{variant}.json"))
            graph.append((env_namespace(root, env), manifests, config))
        edges, errors = network_policy.derived_calls(graph)
        problems += [f"{scope}: {problem}" for problem in errors]
        for env, (namespace, manifests, _) in zip((scope, "platform"), graph):
            derived = {(callee, port, caller) for ns, callee, port, caller in edges if ns == namespace}
            if write:
                outputs.setdefault(env, set()).update(derived)
                continue
            label = scope if env == scope else PLATFORMS[scope]
            problems += [f"{label}: {problem}" for problem in network_policy.service_port_problems(manifests, namespace)]
            service_dir = os.path.join(root, "deploy", "envs", env, "service")
            guarded = {os.path.splitext(name)[0] for name in os.listdir(service_dir)} if os.path.isdir(service_dir) else set()
            problems += [f"{label}: {problem}" for problem in network_policy.caller_problems(callers, derived, guarded, network_policy.accounts(manifests))]
            allowed, errors = network_policy.allowed_calls(manifests, namespace)
            problems += [f"{label}: {problem}" for problem in errors]
            for callee, port, caller in sorted(derived - allowed, key=str):
                problems.append(f"{label}: {caller} calls {callee} on port {port}, but no NetworkPolicy allows it, run make network-policy")
            for callee, port, caller in sorted(allowed - derived, key=str):
                problems.append(f"{label}: a NetworkPolicy lets {caller} reach {callee} on port {port}, but nothing in deploy/envs makes that call, run make network-policy")
    for env, derived in outputs.items():
        path = os.path.join(root, "deploy", "envs", env, "network-policy", "calls.yaml")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(network_policy.values_yaml(derived))
        print(f"check-deploy: wrote {os.path.relpath(path, root)} with {len(derived)} allowed calls")
    return problems


def env_namespace(root, env):
    return re.search(r"^namespace: *(\S+)", read(os.path.join(root, "deploy", "envs", env, "gitops.yaml")), re.MULTILINE).group(1)


def admission_policies(root, rendered_dir):
    problems, owners = [], {}
    for env in admission_policy.REFUSING_ENVS:
        namespace = env_namespace(root, env)
        rendered = os.path.join(rendered_dir, f"environment-repository-{env}.json")
        manifests = network_policy.load(rendered) if os.path.isfile(rendered) else []
        problems += [f"{env} of the environment repository: {problem}"
                     for problem in admission_policy.problems(namespace, manifests) + admission_policy.action_problems(namespace, manifests, "Deny")]
    for env in sorted(os.listdir(os.path.join(root, "deploy", "envs"))):
        manifests = network_policy.load(os.path.join(rendered_dir, f"{env}.json"))
        namespace = env_namespace(root, env)
        problems += [f"{env}: {problem}" for problem in admission_policy.problems(namespace, manifests)]
        problems += [f"{env}: {problem}, and the local cluster runs the values of this repository" for problem in admission_policy.action_problems(namespace, manifests, "Warn")]
        for kind in (admission_policy.POLICY, admission_policy.BINDING):
            for name in admission_policy.named(manifests, kind):
                if owners.setdefault((kind, name), env) != env:
                    problems.append(f"{env}: the {kind} {name} is also rendered by {owners[(kind, name)]}, and both are one object of the cluster")
    return problems


def attestation_policies(root, rendered_dir):
    problems = []
    for overlay in sorted(attestation_policy.OVERLAYS):
        manifests = attestation_policy.load(os.path.join(rendered_dir, f"kyverno-{overlay}.json"))
        problems += [f"deploy/kyverno/{overlay}: {problem}" for problem in attestation_policy.problems(root, overlay, manifests)]
    return problems


def gateway_config(root, rendered_dir, write):
    rendered = "".join(line for line in read(os.path.join(rendered_dir, "compose", "gateway.yaml")).splitlines(keepends=True) if not line.startswith("# Source: "))
    path = os.path.join(root, "infra", "docker", "gateway", "config", "gateway.yaml")
    if write:
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(rendered)
        print(f"check-deploy: wrote {os.path.relpath(path, root)}")
        return []
    if not os.path.exists(path) or read(path) != rendered:
        return [f"{os.path.relpath(path, root)} differs from deploy/charts/gateway rendered with infra/docker/gateway/values.yaml, run make gateway-config"]
    return []


def sample_path(pattern):
    return re.sub(r"\[[^\]]*\]\+", lambda part: next(text for text in ("1", "x") if re.fullmatch(part.group(0), text)), pattern)


def limits_that_miss_query_strings(local):
    manifests = network_policy.load(local)
    routes = {manifest["metadata"]["name"]: manifest for manifest in manifests if manifest.get("kind") == "HTTPRoute"}
    problems = []
    for policy in manifests:
        if policy.get("kind") != "BackendTrafficPolicy":
            continue
        matches = [match for target in policy["spec"].get("targetRefs", []) if target["kind"] == "HTTPRoute"
                   for rule in routes.get(target["name"], {}).get("spec", {}).get("rules", []) for match in rule.get("matches", [])
                   if match.get("path", {}).get("type") == "RegularExpression"]
        for number, rule in enumerate(policy["spec"].get("rateLimit", {}).get("global", {}).get("rules", []), 1):
            for selector in rule.get("clientSelectors", []):
                if selector.get("path", {}).get("type") != "RegularExpression":
                    continue
                methods = {method["value"] for method in selector.get("methods", [])}
                for match in matches:
                    path = sample_path(match["path"]["value"])
                    if (not methods or match.get("method") in methods) and re.fullmatch(selector["path"]["value"], path) \
                            and not re.fullmatch(selector["path"]["value"], f"{path}?planted=1"):
                        problems.append(f"{policy['metadata']['name']}: rate limit rule {number} counts {match.get('method')} {path}, but not the same request with a query string")
    return problems


def demo_shop_where_none_runs(rendered_dir):
    problems = []
    for env in ENVS_WITHOUT_DEMO_SHOP:
        for manifest in network_policy.load(os.path.join(rendered_dir, f"{env}.json")):
            kind, name = manifest.get("kind"), manifest["metadata"]["name"]
            text = json.dumps(manifest)
            if kind == "Gateway":
                if any(listener["name"] == DEMO_SHOP_LISTENER for listener in manifest["spec"]["listeners"]):
                    problems.append(f"{env}: the Gateway {name} has the listener {DEMO_SHOP_LISTENER}, but {env} runs no demo shop")
            elif name in DEMO_SHOP_NAMES:
                problems.append(f"{env}: renders the {kind} {name}, but {env} runs no demo shop")
            elif any(f'"{part}"' in text for part in DEMO_SHOP_NAMES):
                problems.append(f"{env}: the {kind} {name} names a part of the demo shop, but {env} runs no demo shop")
            if DEMO_SHOP_SECRET_KEY in text:
                problems.append(f"{env}: the {kind} {name} reads {DEMO_SHOP_SECRET_KEY}, but {env} runs no demo shop")
    return problems


def listeners_that_keep_identity_headers(local):
    problems = []
    for policy in network_policy.load(local):
        if policy.get("kind") != "ClientTrafficPolicy":
            continue
        removed = {header.lower() for header in policy["spec"].get("headers", {}).get("earlyRequestHeaders", {}).get("remove", [])}
        for target in policy["spec"].get("targetRefs", []):
            for header in IDENTITY_HEADERS:
                if header.lower() not in removed:
                    problems.append(f"{policy['metadata']['name']}: the listener {target.get('sectionName')} passes {header} from the client, so a request could name who acts or when they signed in")
    return problems


def sign_in_times_the_gateway_writes(local):
    problems = []
    for policy in network_policy.load(local):
        if policy.get("kind") != "SecurityPolicy":
            continue
        for provider in policy["spec"].get("jwt", {}).get("providers", []):
            written = {entry["header"]: entry["claim"] for entry in provider.get("claimToHeaders", [])}
            claim = written.get(SIGN_IN_HEADER)
            if claim not in (None, SIGN_IN_CLAIM):
                problems.append(f"{policy['metadata']['name']}: writes the claim {claim} into {SIGN_IN_HEADER}, which tells payment-service when the staff member signed in")
            if STAFF_GROUPS_HEADER in written and claim is None:
                problems.append(f"{policy['metadata']['name']}: does not write the claim {SIGN_IN_CLAIM} into {SIGN_IN_HEADER}, so payment-service refuses every raise of a payout limit")
    return problems


def compose_gateway_identity(root, rendered_dir):
    manifests = network_policy.load(os.path.join(rendered_dir, "config", "compose-gateway.json"))
    expected, actual, problems = {}, {}, []
    for obj in manifests:
        name = obj["metadata"]["name"]
        if obj["kind"] == "HTTPRoute":
            backends = {ref["name"] for rule in obj["spec"]["rules"] for ref in rule.get("backendRefs", [])}
            if any(backend.endswith("-service") for backend in backends):
                expected[name] = backends
        if obj["kind"] != "EnvoyExtensionPolicy":
            continue
        for lua in obj["spec"].get("lua", []):
            targets = re.findall(r'"/var/run/jaypay/service-tokens/([a-z0-9-]+)"', lua["inline"])
            for ref in obj["spec"]["targetRefs"]:
                if ref["kind"] != "HTTPRoute" or ref["name"] in actual or len(targets) != 1:
                    problems.append(f"{name} must bind one service token to each service route only")
                actual[ref["name"]] = set(targets)
    if not expected or actual != expected:
        problems.append("Compose service token targets must match the backends of service routes exactly")
    proxies = [obj["spec"].get("lua") for obj in manifests if obj["kind"] == "EnvoyProxy"]
    names = [obj["metadata"]["name"] for obj in manifests if obj["kind"] == "EnvoyProxy"]
    bindings = [obj["spec"].get("infrastructure", {}).get("parametersRef")
                for obj in manifests if obj["kind"] == "Gateway"]
    if len(names) != 1 or bindings != [{"group": "gateway.envoyproxy.io", "kind": "EnvoyProxy", "name": names[0]}]:
        problems.append("Compose must bind the gateway to its identity proxy")
    if proxies != [{"validationType": "Strict", "strictValidation": {"allowedPaths": ["/var/run/jaypay/service-tokens"]}}]:
        problems.append("Compose must limit strict Lua validation to the service token directory")
    controller = os.path.join("infra", "docker", "gateway", "envoy-gateway.yaml")
    if not re.search(r"^  enableLua: true$", read(os.path.join(root, controller)), re.MULTILINE):
        problems.append(f"{controller}: extensionApis.enableLua is not true, so the gateway of Compose skips the service tokens and every service refuses it")
    return problems


def compose_identities(root, services, deployed, write=False):
    path = os.path.join(root, compose_identity.PLAN)
    if write:
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(compose_identity.written(compose_identity.plan(services)))
        print(f"check-deploy: wrote {compose_identity.PLAN}")
        return []
    planned = json.loads(read(path)) if os.path.isfile(path) else {}
    local = {name: next((entry.get("value") for entry in container.get("env") or [] if entry["name"] == compose_identity.MODE), None)
             for name, container in deployed.items()}
    return compose_identity.problems(services, planned, local, read(os.path.join(root, compose_identity.SOURCE)))


def lua_policies_the_gateway_skips(root, local):
    names = [policy["metadata"]["name"] for policy in network_policy.load(local) if policy.get("kind") == "EnvoyExtensionPolicy" and policy["spec"].get("lua")]
    if not names:
        return []
    problems = []
    for path in sorted(glob.glob(os.path.join(root, "deploy", "envoy-gateway", "*", "envoy-gateway-config.yaml"))):
        if not re.search(r"^\s+enableLua: true$", read(path), re.MULTILINE):
            problems.append(f"{os.path.relpath(path, root)}: extensionApis.enableLua is not true, so Envoy Gateway skips {', '.join(names)} and answers 500 on every route of its gateway")
    return problems


def password_lists_too_short(root):
    keycloak = os.path.join(root, "infra", "docker", "keycloak")
    problems = []
    for realm_file in sorted(os.listdir(os.path.join(keycloak, "import"))):
        policy = json.loads(read(os.path.join(keycloak, "import", realm_file))).get("passwordPolicy", "")
        for name in PASSWORD_LIST.findall(policy):
            lines = len(read(os.path.join(keycloak, "password-blacklists", name)).splitlines())
            if lines < PASSWORD_LIST_LINES:
                problems.append(f"keycloak: {realm_file} refuses the passwords of {name}, which has {lines} lines, but Keycloak sizes the Bloom filter of the list by its line count, "
                                f"and below {PASSWORD_LIST_LINES} lines the filter refuses good passwords it was never given, about 1 in 1700 at 30 lines. Pad the list with empty lines")
    return problems


def dashboard_queries(dashboard):
    for variable in dashboard.get("templating", {}).get("list", []):
        if variable.get("type") == "query" and variable["name"] != ENVIRONMENT_VARIABLE["name"]:
            query = variable["query"]
            yield f"the variable {variable['name']}", variable["datasource"]["type"], query.get("rawSql") if isinstance(query, dict) else query
    panels = list(dashboard.get("panels", []))
    while panels:
        panel = panels.pop(0)
        panels += panel.get("panels", [])
        for target in panel.get("targets", []):
            source = (target.get("datasource") or panel["datasource"])["type"]
            yield f"the panel {panel['title']}", source, target.get("rawSql") or target.get("expr")


def missing_environment(source, query):
    if source == "prometheus":
        selectors = re.findall(r"\{[^}]*\}", query)
        return not selectors or any(ENVIRONMENT_FILTERS[source] not in selector for selector in selectors)
    if source == "grafana-clickhouse-datasource":
        tables = len(re.findall(r"\bFROM\b", query, re.IGNORECASE))
        return not tables or query.count(ENVIRONMENT_FILTERS[source]) < tables
    return True


def dashboards_blind_to_environment(root):
    directory = os.path.join(root, "infra", "docker", "grafana", "dashboards")
    problems = []
    for name in sorted(os.listdir(directory)):
        dashboard = json.loads(read(os.path.join(directory, name)))
        variables = {variable["name"]: variable for variable in dashboard.get("templating", {}).get("list", [])}
        variable = variables.get(ENVIRONMENT_VARIABLE["name"], {})
        if any(variable.get(key) != value for key, value in ENVIRONMENT_VARIABLE.items()):
            problems.append(f"grafana: {name} has no single-select variable env with All as .*, so it cannot show one environment of the platform Grafana")
        for where, source, query in dashboard_queries(dashboard):
            if missing_environment(source, query or ""):
                problems.append(f"grafana: {where} of {name} reads {source} without {ENVIRONMENT_FILTERS.get(source, 'an environment filter')} in every "
                                f"{'selector' if source == 'prometheus' else 'FROM'}, so it mixes the environments of the platform Grafana")
    return problems


def gateway_images_by_tag(rendered_dir):
    images = set()
    for path in (os.path.join(rendered_dir, "envoy-gateway.json"), os.path.join(rendered_dir, "config", "envoy-gateway.json")):
        for line in read(path).splitlines():
            images.update(image_scan.image_values(json.loads(line)))
    return [f"envoy-gateway: deploy/envoy-gateway/local runs {image} by tag, pin it by digest" for image in sorted(images) if "@sha256:" not in image]


def site_urls(root, services, local):
    containers = rendered_containers(local, "StatefulSet")
    deployed_env = {entry["name"]: entry.get("value") for entry in containers.get("keycloak", {}).get("env") or []}
    compose_env = services.get("keycloak", {}).get("environment") or {}
    shop_env = {entry["name"]: entry.get("value") for entry in rendered_containers(local, "Deployment").get("shop-server", {}).get("env") or []}
    partner = re.search(r"^const jayPayUrl = '([^']*)'$", read(os.path.join(root, "frontend", "apps", "partner", "src", "keycloak.ts")), re.MULTILINE)
    return [
        ("frontend/apps/partner/src/keycloak.ts: jayPayUrl", partner.group(1) if partner else None, "web"),
        *((f"compose.yaml: keycloak {key}", compose_env.get(key), listener) for key, listener in SITE_URLS.items()),
        *((f"deploy/envs/local: keycloak {key}", deployed_env.get(key), listener) for key, listener in SITE_URLS.items()),
        *((f"compose.yaml: shop-server {key}", (services.get("shop-server", {}).get("environment") or {}).get(key), listener) for key, listener in SHOP_URLS.items()),
        *((f"deploy/envs/local: shop-server {key}", shop_env.get(key), listener) for key, listener in SHOP_URLS.items()),
    ]


def site_ports(root, services, local):
    listeners = {listener["name"]: listener["port"] for manifest in network_policy.load(local)
                 if manifest.get("kind") == "Gateway" for listener in manifest["spec"]["listeners"]}
    published = {(int(port["published"]), port["target"]) for port in services.get("gateway", {}).get("ports") or []}
    problems = []
    for name, port in sorted(listeners.items()):
        if (port, port) not in published:
            problems.append(f"gateway: the listener {name} of deploy/charts/gateway is on port {port}, but compose.yaml does not publish {port}:{port}")
    for host, container in sorted(published - {(port, port) for port in listeners.values()}):
        problems.append(f"gateway: compose.yaml publishes {host}:{container}, which is no listener of deploy/charts/gateway")
    for where, url, listener in site_urls(root, services, local):
        want = f"http://localhost:{listeners.get(listener)}"
        if url != want:
            problems.append(f"{where} is {url}, but the gateway listener {listener} is {want}")
    return problems


def report(problems, summary):
    for problem in problems:
        print(problem)
    if problems:
        print(f"check-deploy: {len(problems)} problem(s)")
        sys.exit(1)
    print(summary)


def main():
    root = os.path.abspath(sys.argv[1])
    rendered_dir = sys.argv[2]
    if sys.argv[3:] == ["--write-dependency-images"]:
        write_dependency_images(root)
        return
    if sys.argv[3:] == ["--write-network-policy"]:
        report(network_policies(root, rendered_dir, write=True), "check-deploy: run make verify STEPS=charts to check the result")
        return
    if sys.argv[3:] == ["--write-gateway-config"]:
        report(gateway_config(root, rendered_dir, write=True), "check-deploy: run make verify STEPS=charts to check the result")
        return
    if sys.argv[3:] == ["--write-identity-plan"]:
        report(compose_identities(root, compose_services(os.path.join(root, "infra", "docker")), {}, write=True), "check-deploy: run make verify STEPS=charts to check the result")
        return
    local = os.path.join(rendered_dir, "local.json")
    stack = [os.path.join(rendered_dir, f"{env}.json") for env in COMPOSE_ENVS]
    deployed_pods = {name: pod for path in stack for name, pod in rendered_pods(path, "Deployment").items()}
    dependency_pods = {name: pod for path in stack for kind in ("StatefulSet", "DaemonSet") for name, pod in rendered_pods(path, kind).items()}
    deployed = {name: pod["containers"][0] for name, pod in deployed_pods.items()}
    dependencies = {name: pod["containers"][0] for name, pod in dependency_pods.items()}
    job_pods = {name: pod for path in stack for name, pod in rendered_jobs(path).items()}
    services = compose_services(os.path.join(root, "infra", "docker"))
    secret_keys = {line.split("=", 1)[0] for line in read(os.path.join(root, "infra", "docker", ".env.example")).splitlines() if "=" in line}

    problems = trace_identity(root, rendered_dir) + rollout_scrape(rendered_dir) + platform_scope(root, rendered_dir) + tokens_without_a_caller_to_check(rendered_dir)
    expected = set()
    for name, service in workloads(root, services):
        expected.add(name)
        if name not in deployed:
            problems.append(f"{name}: compose.yaml runs it but deploy/envs/local has no workload {name}")
            continue
        problems += compare(name, service, deployed[name], secret_keys, trace_fields=os.path.isfile(os.path.join(root, "deploy", "envs", "local", "service", name.removesuffix(JOBS) + ".yaml")))
        problems += compare_security(name, service, deployed_pods[name])
    for name in sorted(set(deployed) - expected):
        problems.append(f"{name}: deploy/envs/local has it but compose.yaml does not run it")
    for name, container in sorted(dependencies.items()):
        problems += compare_dependency(name, services.get(name), container)
        if name in services:
            problems += compare_security(name, services[name], dependency_pods[name])
    backend_images = {image: service for service, image in service_images.load(root).items()}
    for name, pod in sorted(job_pods.items()):
        container = pod["containers"][0]
        if name not in services:
            problems.append(f"{name}: deploy/envs/local runs the Job {name} but compose.yaml does not")
            continue
        of_a_service = backend_images.get(services[name].get("image"))
        if of_a_service:
            problems += compare(name, services[name], container, secret_keys)
            if container.get("image") != (deployed.get(of_a_service) or {}).get("image"):
                problems.append(f"{name}: the Job runs {container.get('image')}, not the image of {of_a_service}")
        else:
            problems += sorted(set(compare(name, services[name], container, secret_keys) + compare_dependency(name, services[name], container)))
        problems += compare_security(name, services[name], pod)
    every_env = [os.path.join(rendered_dir, f"{env}.json") for env in sorted(os.listdir(os.path.join(root, "deploy", "envs")))]
    every_env += sorted(glob.glob(os.path.join(rendered_dir, "environment-repository-*.json")))
    problems += [problem for path in every_env for problem in credentials_of_migrations_in_deployments(path)]
    problems += compose_hardening(services)
    problems += shared_memory_of_postgres(services, every_env)
    platform_stack = stack + [os.path.join(rendered_dir, variant + ".json") for variant in PLATFORMS.values() if variant != "platform"]
    problems += [problem for path in platform_stack for problem in pods_blind_to_their_files(path)]
    problems += [problem for path in platform_stack for problem in volumes_their_pods_cannot_write(path)]
    problems += [problem for path in platform_stack for problem in collector_start.problems([json.loads(line) for line in read(path).splitlines()])]
    problems += [problem for path in every_env for problem in database_connections.problems([json.loads(line) for line in read(path).splitlines()])]
    problems += database_connections.compose_problems(services)
    problems += [problem for path in every_env
                 for problem in scheduled_jobs.problems(root, os.path.splitext(os.path.basename(path))[0], [json.loads(line) for line in read(path).splitlines()])]
    problems += scheduled_jobs.compose_problems(services)
    problems += [problem for path in every_env
                 for problem in payouts_by_batch.problems(os.path.splitext(os.path.basename(path))[0],
                                                         payouts_by_batch.of_manifests([json.loads(line) for line in read(path).splitlines()]))]
    problems += payouts_by_batch.problems("compose.yaml", payouts_by_batch.of_compose(services))
    problems += unpulled_images(root, rendered_dir)
    problems += rendered_secrets(root, rendered_dir)
    problems += authorities_named_and_not_mounted(rendered_dir)
    problems += gitops_boundaries(root, rendered_dir)
    problems += bootstrap_selectors(rendered_dir)
    problems += repo_server_mount(rendered_dir)
    problems += network_policies(root, rendered_dir, write=False)
    problems += admission_policies(root, rendered_dir)
    problems += attestation_policies(root, rendered_dir)
    problems += gateway_config(root, rendered_dir, write=False)
    problems += site_ports(root, services, local)
    problems += limits_that_miss_query_strings(local)
    problems += listeners_that_keep_identity_headers(local)
    problems += sign_in_times_the_gateway_writes(local)
    problems += compose_gateway_identity(root, rendered_dir)
    problems += compose_identities(root, services, deployed)
    problems += lua_policies_the_gateway_skips(root, local)
    problems += demo_shop_where_none_runs(rendered_dir)
    problems += password_lists_too_short(root)
    problems += gateway_images_by_tag(rendered_dir)
    problems += dashboards_blind_to_environment(root)
    report(problems, f"check-deploy: deploy/envs/local and compose.yaml agree on {len(expected)} workloads, {len(dependencies)} dependencies and {len(job_pods)} job{'' if len(job_pods) == 1 else 's'}, every NetworkPolicy matches the calls, every environment binds the three pod rules to its namespace, warns in this repository and refuses in the environment repository, the image policies check the provenance of the images of this repository, the site addresses match the gateway listeners, and every dashboard query filters by the environment")


if __name__ == "__main__":
    main()
