import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile


CONTEXT = "kind-jaypay"
REPOSITORY = "file:///jaypay/git/jaypay.git"


def local_config(config):
    cluster, = config["clusters"]
    user, = config["users"]
    context, = config["contexts"]
    if not config["current-context"] == cluster["name"] == user["name"] == context["name"] == CONTEXT:
        return False
    connection = cluster["cluster"]
    credentials = user["user"]
    address = re.fullmatch(r"https://127\.0\.0\.1:([1-9][0-9]{0,4})", connection["server"])
    return (address and int(address[1]) <= 65535
            and context["context"] == {"cluster": CONTEXT, "user": CONTEXT}
            and set(connection) == {"server", "certificate-authority-data"}
            and connection["certificate-authority-data"]
            and set(credentials) == {"client-certificate-data", "client-key-data"}
            and all(credentials.values()))


def local_destination(spec, name):
    source = spec["source"]
    if (spec["project"] != name or "sources" in spec or source["repoURL"] != REPOSITORY
            or source["targetRevision"] != "local"
            or spec["destination"] != {"namespace": name, "server": "https://kubernetes.default.svc"}):
        return False
    return name == "local" or (name == "platform" and source["helm"]["parameters"] == [
        {"name": "clusterEnvironment", "value": "local", "forceString": True}])


def local_sets(items):
    if len(items) != 2 or {item["metadata"]["name"] for item in items} != {"local", "platform"}:
        return False
    for item in items:
        metadata = item["metadata"]
        generator, = item["spec"]["generators"]
        if (metadata.get("deletionTimestamp") or metadata["namespace"] != "argocd"
                or metadata["labels"]["app.kubernetes.io/part-of"] != "jaypay"
                or not local_destination(item["spec"]["template"]["spec"], metadata["name"])
                or set(generator) != {"git"} or generator["git"]["repoURL"] != REPOSITORY):
            return False
    return True


def launch(home):
    snapshot = Path(home) / "kubeconfig"
    snapshot.write_bytes(Path("build/k8s/kubeconfig").read_bytes())
    env = {"HOME": home, "KUBECONFIG": str(snapshot), "PATH": os.environ["PATH"]}

    def output(*command):
        return subprocess.check_output(command, env=env, stderr=subprocess.DEVNULL, text=True, timeout=15)

    pin, = re.findall(r"^ARGOCD_VERSION=(v\d+\.\d+\.\d+)$", Path("scripts/verify/verify.sh").read_text(), re.M)
    if output("argocd", "version", "--client", "--short").strip() != f"argocd: {pin}":
        sys.exit(f"Install the pinned Argo CD CLI {pin}.")
    config = output("kubectl", "config", "view", "--minify", "-o", "json")
    if not local_config(json.loads(config)):
        sys.exit("Expected the local JayPay kind kubeconfig.")
    target = ["--context", CONTEXT, "--namespace", "argocd", "--kubeconfig", str(snapshot)]
    sets = output("kubectl", "get", "applicationsets.argoproj.io", *target, "-o", "json")
    if not local_sets(json.loads(sets)["items"]):
        sys.exit("Expected only the JayPay local and platform ApplicationSets.")
    namespaces = output("kubectl", "get", "namespace", "platform", "dev", "staging", "prod",
                        "--ignore-not-found", *target, "-o", "json")
    platform, = json.loads(namespaces)["items"]
    metadata = platform["metadata"]
    if (metadata["name"] != "platform" or metadata.get("deletionTimestamp")
            or metadata["labels"]["jaypay.io/environment"] != "local"):
        sys.exit("The platform namespace must belong to local.")
    apps = json.loads(output("kubectl", "get", "applications.argoproj.io", *target, "-o", "json"))["items"]
    if ({app["spec"]["project"] for app in apps} != {"local", "platform"}
            or not all(local_destination(app["spec"], app["spec"]["project"]) for app in apps)):
        sys.exit("Expected Applications for this local cluster only.")
    print("Warning! This unauthenticated UI has your Kubernetes write access. "
          "Use a trusted single-user host. Never share or forward this port. Press Ctrl-C to stop.",
          file=sys.stderr, flush=True)
    return subprocess.run(["argocd", "admin", "dashboard", *target, "--address", "127.0.0.1", "--port", "18080"],
                          env=env).returncode


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        with tempfile.TemporaryDirectory() as directory:
            sys.exit(launch(directory))
    except KeyboardInterrupt:
        sys.exit(130)
    except (OSError, subprocess.SubprocessError, KeyError, TypeError, ValueError):
        sys.exit("Cannot verify the local dashboard. Check kubectl, argocd and the JayPay kind cluster.")
