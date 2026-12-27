import hashlib
from copy import deepcopy
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from contextlib import ExitStack

from oci_compatibility import compare, docker_env, readable, services


GRPC = "fullstorydev/grpcurl:v1.9.3@sha256:085e183ca334eb4e81ca81ee12cbb2b2737505d1d77f5e33dabc5d066593d998"
NGINX = "nginx:1.31.11-alpine-slim@sha256:16e1ee2677b0d3bd86f318c5d92e53e77fd84ee60a51313f712b805367059865"
PINS = Path("scripts/verify/verify.sh").read_text()
ARGO_VERSION, = re.findall(r"^ARGOCD_VERSION=(v[0-9.]+)$", PINS, re.MULTILINE)
ARGO, = re.findall(r"^ARGOCD_IMAGE=(quay.io/argoproj/argocd:\$ARGOCD_VERSION@sha256:[a-f0-9]{64})$", PINS, re.MULTILINE)
ARGO = ARGO.replace("$ARGOCD_VERSION", ARGO_VERSION)
VALKEY, = re.findall(r"image: (valkey/valkey:[\w.-]+@sha256:[a-f0-9]{64})",
                     Path("deploy/envoy-gateway/local/valkey.yaml").read_text())
LOCAL = "127.0.0.1:8090"
OCI = "oci://" + LOCAL + "/service"
VALUES = "http://" + LOCAL + "/values.git"
DOCKER = ["docker", "run", "--pull=never", "--rm", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true"]


def fixture(root, replicas):
    repo = root / "values.git"
    repo.mkdir()
    env = {"PATH": os.environ["PATH"], "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull}

    def git(*args):
        return subprocess.check_output(["git", *args], env=env, cwd=repo, text=True).strip()

    def add(name, content):
        blob = subprocess.check_output(["git", "hash-object", "-w", "--stdin"], env=env, cwd=repo,
                                       input=content, text=True).strip()
        git("update-index", "--add", "--cacheinfo", "100644", blob, name)

    git("init", "--bare", "--initial-branch=main")
    values = Path("deploy/envs/dev")
    add("service.yaml", (values / "service.yaml").read_text())
    payment = (values / "service/payment-service.yaml").read_text()
    revisions = []
    scaled = re.sub(r"^replicas:.*$", "", payment, flags=re.MULTILINE) + f"\nreplicas: {replicas}\n"
    for label, content in [("baseline", payment), ("scaled", scaled)]:
        add("payment-service.yaml", content)
        parent = ["-p", revisions[-1]] if revisions else []
        revisions.append(git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.org",
                             "commit-tree", git("write-tree"), "-m", label, *parent))
        git("update-ref", "refs/heads/main", revisions[-1])
    git("update-server-info")
    return revisions


def package(root, package_bytes):
    path = root / "v2/service"
    (path / "blobs").mkdir(parents=True)
    (path / "manifests").mkdir()

    def store(data, media, directory="blobs"):
        digest = "sha256:" + hashlib.sha256(data).hexdigest()
        (path / directory / digest).write_bytes(data)
        return {"mediaType": media, "size": len(data), "digest": digest}

    version, = re.findall(r"^version: (\S+)$", Path("deploy/charts/service/Chart.yaml").read_text(), re.MULTILINE)
    config = json.dumps({"name": "service", "version": version, "apiVersion": "v2"}).encode()
    media = "application/vnd.oci.image.manifest.v1+json"
    manifest = {"schemaVersion": 2, "mediaType": media,
                "config": store(config, "application/vnd.cncf.helm.config.v1+json"),
                "layers": [store(package_bytes, "application/vnd.cncf.helm.chart.content.v1.tar+gzip")]}
    return store(json.dumps(manifest).encode(), media, "manifests")["digest"]


def run(root, digest, expected):
    changed = deepcopy(expected)
    deployment, = [item for item in changed
                   if item["kind"] == "Deployment" and item["metadata"]["name"] == "payment-service"]
    deployment["spec"]["replicas"] += 1
    baseline, scaled = fixture(root, deployment["spec"]["replicas"])
    (root / "nginx.conf").write_text("""
pid /tmp/nginx.pid;
error_log stderr;
events {}
http {
  access_log off;
  client_body_temp_path /tmp/body;
  proxy_temp_path /tmp/proxy;
  fastcgi_temp_path /tmp/fastcgi;
  uwsgi_temp_path /tmp/uwsgi;
  scgi_temp_path /tmp/scgi;
  server {
    listen 127.0.0.1:8090;
    root /fixture;
    location = /v2/ { return 200 '{}'; }
    location /v2/service/manifests/ {
      default_type application/vnd.oci.image.manifest.v1+json;
      add_header Docker-Content-Digest DIGEST;
    }
  }
}
""".replace("DIGEST", digest))
    (root / "argo-oci.proto").write_bytes(Path(__file__).with_suffix(".proto").read_bytes())
    readable(root)
    mount = ["--volume", str(root.resolve()) + ":/fixture:ro"]
    with ExitStack() as cleanup:
        def start(*args):
            container = subprocess.check_output([*DOCKER, "-d", *args], text=True, env=docker_env()).strip()
            cleanup.callback(subprocess.run, ["docker", "stop", "-t", "1", container], stdout=subprocess.DEVNULL, env=docker_env())
            return container

        cache = start("--network", "none", "--user", "999:999", VALKEY, "valkey-server", "--save", "")
        network = ["--network", "container:" + cache]
        start(*network, *mount, "--user", "65534:65534", "--entrypoint", "nginx", NGINX,
              "-c", "/fixture/nginx.conf", "-g", "daemon off;")
        start(*network, "-e", "ARGOCD_GPG_ENABLED=false", "--entrypoint", "argocd-repo-server",
              ARGO, "--client-ca-path=", "--disable-tls", "--redis", "127.0.0.1:6379")

        def render(revision, digest):
            request = {"repo": {"repo": OCI, "type": "oci", "insecureOCIForceHttp": True},
                       "revision": digest, "noCache": True, "appName": "payment-service", "namespace": "dev",
                       "applicationSource": {"repoURL": OCI, "path": ".", "targetRevision": digest,
                                             "helm": {"valueFiles": ["$values/service.yaml", "$values/payment-service.yaml"], "releaseName": "payment-service"}},
                       "hasMultipleSources": True,
                       "refSources": {"$values": {"repo": {"repo": VALUES, "type": "git"}, "targetRevision": revision}}}
            cmd = [*DOCKER, "-i", *network, *mount, GRPC, "-plaintext", "-max-time", "30",
                   "-import-path", "/fixture", "-proto", "argo-oci.proto", "-d", "@", "127.0.0.1:8081",
                   "repository.RepoServerService/GenerateManifest"]
            deadline = time.monotonic() + 15
            while True:
                result = subprocess.run(cmd, input=json.dumps(request), capture_output=True, text=True, timeout=45, env=docker_env())
                if "connection refused" not in result.stderr.lower() or time.monotonic() >= deadline:
                    return result

        for revision, wanted in [(baseline, expected), (scaled, changed), (baseline, expected)]:
            result = render(revision, digest)
            if result.returncode:
                raise SystemExit("Argo CD did not generate a manifest")
            actual = [json.loads(item) for item in json.loads(result.stdout)["manifests"]]
            compare(wanted, actual, ["payment-service"])
            print(ARGO_VERSION, digest, revision, len(actual), "objects match")
        missing = "sha256:" + "0" * 64
        result = render(baseline, missing)
        if not result.returncode or "not found" not in result.stderr.lower() or missing not in result.stderr:
            raise SystemExit("Argo CD did not reject a missing OCI manifest as expected")
        print("Argo CD rejected a missing OCI manifest")


if __name__ == "__main__":
    for image in [ARGO, VALKEY, NGINX, GRPC]:
        subprocess.run(["scripts/verify/pull-image.sh", image], check=True, env=docker_env())
    (expected, package_bytes), = [(items, data) for name, items, _, data in services() if name == "payment-service"]
    Path("build").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="build") as directory:
        path = Path(directory) / "fixture"
        path.mkdir()
        run(path, package(path, package_bytes), expected)
