import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def fingerprint(images, arch):
    usage = subprocess.run(["docker", "image", "inspect", "--help"], check=True, capture_output=True, text=True)
    platform = ["--platform", f"linux/{arch}"] if "--platform" in usage.stdout else []
    result = subprocess.run(["docker", "image", "inspect", *platform, "--format", "{{.Os}}/{{.Architecture}} {{.Id}}", *images],
                            check=True, capture_output=True, text=True)
    rows = result.stdout.splitlines()
    if arch not in ("amd64", "arm64") or not images or len(rows) != len(images):
        sys.exit("Incomplete image list or invalid platform")
    digest = hashlib.sha256()
    for image, row in zip(images, rows):
        if not re.fullmatch(f"linux/{arch} sha256:[a-f0-9]{{64}}", row):
            sys.exit(f"Expected a linux/{arch} image ID for {image}")
        digest.update(f"{image} {row}\n".encode())
    return digest.hexdigest()


def scan_notice(images, path):
    records = []
    missing = []
    for arch in ("amd64", "arm64"):
        raw = os.environ.get(f"{arch.upper()}_SCAN")
        if not raw:
            continue
        start = len(records)
        try:
            report = json.loads(raw)
        except (ValueError, RecursionError):
            report = None
        for item in report if isinstance(report, list) else []:
            if not isinstance(item, dict) or item.get("image") not in images:
                continue
            if not isinstance(item.get("error"), bool):
                continue
            if not all(type(item.get(key)) is int and 0 <= item[key] <= 1_000_000 for key in ("blocked", "unused")):
                continue
            records.append(dict(image=f"{item['image']} [{arch}]", blocked=item["blocked"],
                                unused=item["unused"], error=item["error"]))
        if len(records) == start:
            missing.append(dict(image=arch, blocked=0, unused=0, error=True))
    if records:
        path.write_text(json.dumps(records + missing), encoding="utf-8")
    else:
        path.unlink(missing_ok=True)


def main(command, names):
    if command == "scan-notice":
        scan_notice([f"jaypay/{name}" for name in names], Path(os.environ["SCAN_RESULT"]))
        return
    images = [f"jaypay/{name}:latest" for name in names]
    arch = os.environ["ARCH"]
    if command == "image-fingerprint":
        print(fingerprint(images, arch))
        return
    archive = os.environ["ARCHIVE"]
    expected = os.environ["FINGERPRINT"]
    if not re.fullmatch("[a-f0-9]{64}", expected):
        sys.exit("Missing or invalid image fingerprint")
    if command == "load-images":
        subprocess.run(["docker", "load", "--platform", f"linux/{arch}", "--input", archive], check=True, stdout=subprocess.DEVNULL)
    if fingerprint(images, arch) != expected:
        sys.exit("The images differ from those checked before the scan")
    if command == "save-images":
        subprocess.run(["docker", "save", "--platform", f"linux/{arch}", "--output", archive, *images], check=True)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
