#!/usr/bin/env python3
import os
import re
import sys

SKIPPED_DIRS = {".git", ".claude", ".audit", ".terraform", "node_modules", "build", "dist", "target"}
MARKER = re.compile(rb"^(<{7}|\|{7}|>{7})( |\r?$)")

root = sys.argv[1] if len(sys.argv) > 1 else "."
found = 0
for folder, dirs, files in os.walk(root):
    dirs[:] = [name for name in dirs if name not in SKIPPED_DIRS]
    for name in files:
        path = os.path.join(folder, name)
        try:
            with open(path, "rb") as handle:
                lines = handle.read().split(b"\n")
        except OSError:
            continue
        for number, line in enumerate(lines, 1):
            if MARKER.match(line):
                print(f"{os.path.relpath(path, root)}:{number}: a conflict marker that a merge left")
                found += 1
sys.exit(1 if found else 0)
