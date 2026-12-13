import copy
import json
import sys


def uris(result):
    return [
        location.get("physicalLocation", {}).get("artifactLocation", {}).get("uri", "")
        for location in result.get("locations", [])
    ]


def split(report, prefix):
    inside, outside = copy.deepcopy(report), copy.deepcopy(report)
    for run, run_inside, run_outside in zip(report.get("runs", []), inside["runs"], outside["runs"]):
        results = run.get("results", [])
        run_inside["results"] = [result for result in results if any(uri.startswith(prefix) for uri in uris(result))]
        run_outside["results"] = [
            result for result in results if not any(uri.startswith(prefix) for uri in uris(result))
        ]
    return inside, outside


def main():
    source, prefix, inside_path, outside_path = sys.argv[1:5]
    with open(source, encoding="utf-8") as file:
        report = json.load(file)
    inside, outside = split(report, prefix)
    for path, part in ((inside_path, inside), (outside_path, outside)):
        with open(path, "w", encoding="utf-8") as file:
            json.dump(part, file)
    count = sum(len(run["results"]) for run in inside["runs"]), sum(len(run["results"]) for run in outside["runs"])
    print(f"{count[0]} findings under {prefix}, {count[1]} outside it")
    return 0


if __name__ == "__main__":
    sys.exit(main())
