import json
import sys


def containers(kind, manifests):
    found = []
    for manifest in manifests:
        if manifest["kind"] != kind:
            continue
        container = manifest["spec"]["template"]["spec"]["containers"][0]
        each = (container["name"], container["image"], container.get("imagePullPolicy", ""))
        if each not in found:
            found.append(each)
    return found


def main(kind, paths):
    manifests = [json.loads(line) for path in paths for line in open(f"{path}.json")]
    for each in containers(kind, manifests):
        print(*each)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
