import glob
import os
import re
import sys

CHANGING = ("POST", "PUT", "PATCH", "DELETE")
DOCUMENT = os.path.join("docs", "change-records.md")


def routes_of(source):
    found = []
    for start in re.finditer(r'\.route\(\s*"([^"]+)"', source):
        depth, end = 1, start.end()
        while depth and end < len(source):
            depth += {"(": 1, ")": -1}.get(source[end], 0)
            end += 1
        handlers = source[start.end():end]
        for method in re.findall(r"(?<![A-Za-z0-9_])(get|post|put|patch|delete)\(", handlers):
            found.append((method.upper(), start.group(1)))
    return found


def changing_routes(root):
    found = set()
    adapters = os.path.join(root, "backend", "services", "*", "src", "adapter")
    for path in glob.glob(os.path.join(adapters, "web.rs")) + glob.glob(os.path.join(adapters, "web", "*.rs")):
        service = os.path.relpath(path, os.path.join(root, "backend", "services")).split(os.sep)[0]
        with open(path, encoding="utf-8") as handle:
            for method, route in routes_of(handle.read()):
                if method in CHANGING:
                    found.add((service, method, route))
    return found


def table_of(text):
    rows = {}
    for line in text.splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) != 4:
            continue
        match = re.fullmatch(r"`([A-Z]+) (\S+)`", cells[1])
        if match:
            rows[(cells[0], match.group(1), match.group(2))] = (cells[2], cells[3])
    return rows


def recorded_in_tests(root, service):
    path = os.path.join(root, "backend", "services", service, "tests", "change_records.rs")
    if not os.path.exists(path):
        return set()
    with open(path, encoding="utf-8") as handle:
        source = handle.read()
    listed = re.search(r"const RECORDED: &\[\(&str, &str\)\] = &\[(.*?)\];", source, re.S)
    if not listed:
        return set()
    return set(re.findall(r'\(\s*"([A-Z]+)",\s*"([^"]+)"\s*,?\s*\)', listed.group(1)))


def problems(root):
    with open(os.path.join(root, DOCUMENT), encoding="utf-8") as handle:
        table = table_of(handle.read())
    routes = changing_routes(root)
    found = []
    for service, method, route in sorted(routes - table.keys()):
        found.append(f"{service} {method} {route} changes data and has no row in {DOCUMENT}")
    for service, method, route in sorted(table.keys() - routes):
        found.append(f"{service} {method} {route} has a row in {DOCUMENT} but no route")
    for (service, method, route), (record, why) in sorted(table.items()):
        if record == "Recorded":
            if (method, route) not in recorded_in_tests(root, service):
                found.append(f"{service} {method} {route} is Recorded but missing from RECORDED in its tests/change_records.rs")
        elif record == "Exempt":
            if len(why.split()) < 3:
                found.append(f"{service} {method} {route} is Exempt without a reason")
        else:
            found.append(f"{service} {method} {route} is neither Recorded nor Exempt")
    return found


def main():
    root = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
    found = problems(root)
    for problem in found:
        print(problem, file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
