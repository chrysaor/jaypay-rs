import json
import os
import re
import sys

FOLDER = os.path.join("docs", "events")
DOCUMENT = os.path.join(FOLDER, "asyncapi.json")
SCHEMAS = os.path.join(FOLDER, "schemas")
PAGE = os.path.join("docs", "events.md")
SERVICES = os.path.join("backend", "services")
SHARED = os.path.join("backend", "libs", "common", "src", "flow.rs")
HEADING = "## The events\n\n"
TOPIC = re.compile(r'pub const TOPIC: &str = "([^"]+)";')
WRITES_SHARED = "FlowEvents::start("
READS_SHARED = "flow::consume_steps("
WRITES_OWN = "Producer::new("
READS_OWN = "Subscription::new("
ACTIONS = {"send": "writes", "receive": "reads"}


def text(path):
    with open(path, encoding="utf-8") as file:
        return file.read()


def sources(root, service):
    folder = os.path.join(root, SERVICES, service, "src")
    found = []
    for parent, _, names in os.walk(folder):
        found.extend(text(os.path.join(parent, name)) for name in sorted(names) if name.endswith(".rs"))
    return found


def used(root):
    shared = TOPIC.search(text(os.path.join(root, SHARED)))
    found = set()
    for service in sorted(os.listdir(os.path.join(root, SERVICES))):
        files = sources(root, service)
        if not files:
            continue
        whole = "\n".join(files)
        if shared and WRITES_SHARED in whole:
            found.add((service, "writes", shared.group(1)))
        if shared and READS_SHARED in whole:
            found.add((service, "reads", shared.group(1)))
        for topic in TOPIC.findall(whole):
            if WRITES_OWN in whole:
                found.add((service, "writes", topic))
            if READS_OWN in whole:
                found.add((service, "reads", topic))
    return found


def target(reference):
    return reference["$ref"].rsplit("/", 1)[1]


def named(document):
    found = set()
    for operation in document.get("operations", {}).values():
        channel = document["channels"][target(operation["channel"])]
        found.add((operation.get("x-service"), ACTIONS.get(operation.get("action")), channel["address"]))
    return found


def references(value):
    if isinstance(value, dict):
        for key, inner in value.items():
            if key == "$ref" and isinstance(inner, str) and not inner.startswith("#"):
                yield inner
            else:
                yield from references(inner)
    elif isinstance(value, list):
        for inner in value:
            yield from references(inner)


def payload(document, kind):
    for reference in references(document["components"]["messages"][kind]):
        name = os.path.basename(reference)
        if name != "envelope.json":
            return name
    return None


def rows(root, document):
    lines = [
        "| Type | Topic | Written by | Read by | `subject` | Newest version | Payload |",
        "| --- | --- | --- | --- | --- | --- | --- |",
    ]
    pairs = named(document)
    for channel in document["channels"].values():
        topic = channel["address"]
        for kind in channel["messages"]:
            file = payload(document, kind)
            schema = json.loads(text(os.path.join(root, SCHEMAS, file)))
            version = re.search(r"\.v(\d+)\.json$", file).group(1)
            writers = sorted(service for service, action, where in pairs if action == "writes" and where == topic)
            readers = sorted(service for service, action, where in pairs if action == "reads" and where == topic)
            fields = ", ".join(f"`{name}`" for name in schema["properties"])
            lines.append(
                f"| `{kind}` | `{topic}` | {', '.join(writers)} | {', '.join(readers)} "
                f"| {channel['x-subject']} | {version} | {fields} |"
            )
    return "\n".join(lines) + "\n"


def section(page):
    start = page.find(HEADING)
    if start < 0:
        return None
    start += len(HEADING)
    end = page.find("\n## ", start)
    return start, len(page) if end < 0 else end + 1


def problems(root):
    try:
        document = json.loads(text(os.path.join(root, DOCUMENT)))
    except (OSError, ValueError) as failure:
        return [f"{DOCUMENT} cannot be read: {failure}"]
    found = []
    in_code = used(root)
    in_document = named(document)
    for service, action, topic in sorted(in_code - in_document, key=str):
        found.append(f"{service} {action} {topic} and {DOCUMENT} does not say so")
    for service, action, topic in sorted(in_document - in_code, key=str):
        found.append(f"{DOCUMENT} says {service} {action} {topic} and the code does not")
    wanted = {os.path.basename(reference) for reference in references(document)}
    present = set(os.listdir(os.path.join(root, SCHEMAS)))
    for name in sorted(wanted - present):
        found.append(f"{DOCUMENT} names the schema {name} and {SCHEMAS} has no such file")
    for name in sorted(present - wanted):
        found.append(f"{SCHEMAS} has {name} and {DOCUMENT} does not name it")
    for name in sorted(wanted & present):
        try:
            json.loads(text(os.path.join(root, SCHEMAS, name)))
        except ValueError as failure:
            found.append(f"{name} in {SCHEMAS} is not JSON: {failure}")
    if found:
        return found
    page = text(os.path.join(root, PAGE))
    place = section(page)
    if place is None or page[place[0] : place[1]].strip("\n") != rows(root, document).strip("\n"):
        found.append(f"The events table of {PAGE} differs from {DOCUMENT}. Run make events")
    return found


def write(root):
    document = json.loads(text(os.path.join(root, DOCUMENT)))
    path = os.path.join(root, PAGE)
    page = text(path)
    start, end = section(page)
    with open(path, "w", encoding="utf-8") as file:
        file.write(page[:start] + rows(root, document) + "\n" + page[end:])


def main(arguments):
    root = arguments[1]
    if "--write" in arguments:
        write(root)
    found = problems(root)
    for problem in found:
        print(f"events: {problem}", file=sys.stderr)
    if not found:
        print("events: the topics, the services and the schemas of docs/events match the code")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
