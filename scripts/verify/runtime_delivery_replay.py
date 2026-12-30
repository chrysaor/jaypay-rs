from copy import deepcopy
import json

from runtime_delivery import Book
from runtime_inventory import require
from test_image_scan import finding
from test_runtime_identity import sample
from test_runtime_reports import NOW


def replay():
    data = sample()
    items = [finding(f"ADV-{i}", "example", "HIGH", "1.1") for i in range(49)]
    report = data["reports"][0]
    report["report"]["Results"][0]["Vulnerabilities"] = items
    data["reports"] = [deepcopy(report) for _ in range(6)]
    daily = [dict(id=item["VulnerabilityID"], package=item["PkgName"]) for item in items]
    data["daily"] = [dict(data["descriptors"][1], blocked=daily, error=False)]
    book = Book()
    for worker in ("daily", "runtime"):
        require(book.plan("first", data, NOW, '{"exceptions":[]}', "0.76.2"))
        attempt = book.claim("first", "release", worker)
        require(attempt is not None)
        require(book.claim("first", "release", "daily") is None)
        require(book.claim("first", "release", "runtime") is None)
        require(book.confirm(attempt))
    require(book.claim("first", "release", "daily") is None)
    totals = book.counts()
    require(totals == dict(blocked=len(items), issues=1, alerts=1, pending=0))
    return dict(totals, rows=len(items) * len(data["reports"]))


if __name__ == "__main__":
    print(json.dumps(replay(), sort_keys=True))
