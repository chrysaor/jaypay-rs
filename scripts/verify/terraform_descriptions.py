import json
import sys

KINDS = (("inputs", "variable"), ("outputs", "output"))


def undescribed(document):
    return [
        f"the {kind} {entry['name']} has no description"
        for section, kind in KINDS
        for entry in document.get(section) or []
        if not (entry.get("description") or "").strip()
    ]


def main(arguments):
    if len(arguments) != 1:
        print("usage: terraform_descriptions.py <module> with the JSON of terraform-docs on stdin", file=sys.stderr)
        return 2
    try:
        document = json.load(sys.stdin)
    except ValueError:
        print(f"{arguments[0]}: terraform-docs wrote no JSON", file=sys.stderr)
        return 1
    problems = undescribed(document)
    for problem in problems:
        print(f"{arguments[0]}: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
