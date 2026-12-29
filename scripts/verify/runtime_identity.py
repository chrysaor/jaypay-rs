from copy import deepcopy
import hashlib
import json
import re

from runtime_inventory import DIGEST, KINDS, catalog, named, require, unique_fields


IMAGE_TYPES = {
    "application/vnd.oci.image.manifest.v1+json": (
        "application/vnd.oci.image.config.v1+json",
        {"application/vnd.oci.image.layer.v1.tar" + suffix for suffix in ("", "+gzip", "+zstd")}),
    "application/vnd.docker.distribution.manifest.v2+json": (
        "application/vnd.docker.container.image.v1+json", {"application/vnd.docker.image.rootfs.diff.tar.gzip"}),
}


def descriptor(item):
    require(type(item["size"]) is int and item["size"] > 0)
    require(DIGEST.fullmatch(item["digest"]))


def manifest_configs(manifests):
    require(isinstance(manifests, list) and manifests)
    configs = {}
    for raw in manifests:
        digest = "sha256:" + hashlib.sha256(raw.encode("utf-8")).hexdigest()
        require(digest not in configs)
        manifest = json.loads(raw, object_pairs_hook=unique_fields)
        require(type(manifest["schemaVersion"]) is int and manifest["schemaVersion"] == 2)
        require("artifactType" not in manifest)
        config_type, layer_types = IMAGE_TYPES[manifest["mediaType"]]
        config = manifest["config"]
        descriptor(config)
        require(config["mediaType"] == config_type)
        require(isinstance(manifest["layers"], list) and manifest["layers"])
        for layer in manifest["layers"]:
            descriptor(layer)
            require(layer["mediaType"] in layer_types)
        configs[digest] = config["digest"]
    return configs


def instances(pages, identities):
    for page in pages:
        for pod in page["items"]:
            for kind, statuses in KINDS:
                specs = named(pod["spec"].get(kind, []))
                for name, status in named(pod.get("status", {}).get(statuses, [])).items():
                    instance = status.get("containerID")
                    if instance in identities:
                        yield instance, (pod["metadata"]["uid"], kind, name), specs[name]["image"], status


def resolve(data):
    if "identities" not in data and "manifests" not in data:
        return data, set(), {}
    identities = named(data["identities"], "containerID")
    require(identities)
    configs = manifest_configs(data["manifests"])
    _, indexes, _, _, approved = catalog(data)
    data = dict(data, pages=deepcopy(data["pages"]))
    matched, used, expected = set(), set(), set()
    for instance, key, image, status in instances(data["pages"], identities):
        require(instance not in matched and re.fullmatch(r"containerd://[a-f0-9]{64}", instance))
        evidence = identities[instance]
        require(set(evidence) == {"uid", "kind", "name", "containerID", "config"})
        require((evidence["uid"], evidence["kind"], evidence["name"]) == key)
        require(set(status["state"]) == {"running"})
        repo, index = status["imageID"].split("@")
        require(approved[repo] == index)
        children = indexes[repo, index]
        arch, = [a for a, child in children.items() if configs[child] == evidence["config"]]
        child = children[arch]
        require(image.partition("@")[2] in (index, child))
        status["imageID"] = repo + "@" + child
        matched.add(instance)
        used.update(children.values())
        expected.add((repo, child, "linux/" + arch))
    require(matched == identities.keys() and used == configs.keys())
    return data, expected, configs
