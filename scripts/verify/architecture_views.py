#!/usr/bin/env python3
import os
import re
import sys

FOLDER = os.path.join("docs", "architecture")
INDEX = "README.md"
VIEWS = ["system.md", "data-and-events.md", "devops.md", "operations.md", "security.md", "quality.md", "infrastructure.md", "risks.md"]
SECTIONS = ["Current Architecture", "Assessment", "Target Architecture", "Architecture Evolution", "Next Steps"]
LANGUAGES = ["", "ko", "ja"]
NAMED = re.compile(r"^\d\. \*\*(.+?)\*\*", re.M)
STATES = ["Not Implemented", "Planned", "Partial", "Implemented", "Verified"]
LINK = re.compile(r"\]\(([^)\s]+)\)")
HEADING = re.compile(r"^## (.+)$", re.M)


def read(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


def sections(text):
    return [heading.strip() for heading in HEADING.findall(text)]


def body(text, heading):
    start = text.find(f"## {heading}\n")
    if start < 0:
        return ""
    end = text.find("\n## ", start + 1)
    return text[start:] if end < 0 else text[start:end]


def states(text, heading):
    found = []
    for line in body(text, heading).splitlines():
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if line.startswith("|") and len(cells) >= 2 and cells[1] in STATES:
            found.append(cells[1])
    return found


def targets(text, folder, root):
    found = []
    for target in LINK.findall(text):
        if re.match(r"[a-z]+:", target):
            found.append(target)
        elif not target.startswith("#"):
            path = os.path.normpath(os.path.join(folder, target.split("#")[0]))
            found.append(os.path.relpath(path, root) + ("#" + target.split("#")[1] if "#" in target else ""))
    return found


def problems_of(root):
    problems = []
    english = {}
    for language in LANGUAGES:
        folder = os.path.join(root, FOLDER, language)
        shown = os.path.join(FOLDER, language) if language else FOLDER
        index = os.path.join(folder, INDEX)
        headings = NAMED.findall(read(index)) if os.path.exists(index) else []
        if len(headings) != len(SECTIONS) or (language == "" and headings != SECTIONS):
            problems.append(f"{shown}/{INDEX} does not name the {len(SECTIONS)} sections of a view as a numbered list")
            headings = SECTIONS
        present = sorted(name for name in os.listdir(folder) if name.endswith(".md")) if os.path.isdir(folder) else []
        for name in sorted(set(present) - set(VIEWS) - {INDEX}):
            problems.append(f"{shown}/{name} is not one of the eight views or their index")
        for name in [INDEX] + VIEWS:
            path = os.path.join(folder, name)
            if not os.path.exists(path):
                problems.append(f"{shown}/{name} is missing")
                continue
            text = read(path)
            links = targets(text, folder, root)
            for target in links:
                if not re.match(r"[a-z]+:", target) and not os.path.exists(os.path.join(root, target.split("#")[0])):
                    problems.append(f"{shown}/{name} links to {target}, which does not exist")
            if name in VIEWS and sections(text) != headings:
                problems.append(f"{shown}/{name} has the sections {', '.join(sections(text)) or 'none'}, not {', '.join(headings)}")
            if name in VIEWS and not states(text, headings[1]):
                problems.append(f"{shown}/{name} names no state in its assessment, one of {', '.join(STATES)}")
            facts = (len(sections(text)), states(text, headings[1]) if name in VIEWS else [], sorted(set(link for link in links if not link.startswith(FOLDER))))
            if language == "":
                english[name] = facts
            elif name in english:
                for what, ours, theirs in zip(["sections", "states of its assessment", "links"], facts, english[name]):
                    if ours != theirs:
                        problems.append(f"{shown}/{name} differs from {FOLDER}/{name} in the {what}")
    return problems


if __name__ == "__main__":
    found = problems_of(os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "."))
    for problem in found:
        print(problem)
    if not found:
        print(f"architecture-views: {len(VIEWS)} views and their index in {len(LANGUAGES)} languages hold their sections, states and links")
    sys.exit(1 if found else 0)
