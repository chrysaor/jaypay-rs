import datetime
import http.client
import json
import os
import re
import subprocess
import sys
import urllib.request


UNTIL = datetime.datetime(2026, 1, 1, tzinfo=datetime.timezone.utc)
BASELINE = "64b8d95f77"
CANDIDATE = "75bc9649b6"
REQUESTS = "http_requests_total"
COUNT = "http_request_duration_seconds_count"
BUCKET = "http_request_duration_seconds_bucket"
TABLE = """CREATE TABLE otel.snapshots (
    ts Int64, namespace String, deployment String, revision String,
    pod_uid String, method String, route String, status String,
    metric String, le String, value UInt64
) ENGINE = MergeTree
ORDER BY (namespace, deployment, revision, method, route, pod_uid, metric, status, le, ts)"""


def samples(route):
    scale = 10 if route == "/sufficient" else 1
    for revision, pod, total in [
        (BASELINE, "a", 900), (BASELINE, "b", 100),
        (CANDIDATE, "c", 900), (CANDIDATE, "d", 100),
    ]:
        late = (11 if route == "/miss" else 10) if pod == "d" else 0
        for minute in range(16):
            ts = int(UNTIL.timestamp()) - (15 - minute) * 60
            for status in ("other", "5xx"):
                count = total * scale * minute // 15 if status == "other" else 0
                within = min(count, total * scale - late)
                initial = 100 if status == "other" else 0
                for metric, le, value in [
                    (REQUESTS, "", count), (COUNT, "", count),
                    (BUCKET, "2", within), (BUCKET, "+Inf", count),
                ]:
                    if pod == "d":
                        if route == "/missing" and status == "5xx" and metric == REQUESTS:
                            continue
                        if route == "/bucket" and status == "other" and le == "2":
                            continue
                    reading = initial + value
                    if route == "/reset" and pod == "d" and minute == 7 and metric == REQUESTS:
                        reading = 0
                    yield (ts, "dev", "payment-service", revision, pod, "GET", route,
                           status, metric, le, reading)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def populate(url, routes):
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    rows = ("\t".join(map(str, row)) for route in routes for row in samples(route))
    insert = "INSERT INTO otel.snapshots FORMAT TabSeparated\n" + "\n".join(rows) + "\n"
    for sql in (TABLE, insert):
        request = urllib.request.Request(url, data=sql.encode(), headers={
            "X-ClickHouse-User": "otel", "X-ClickHouse-Key": os.environ["CLICKHOUSE_PASSWORD"],
            "Content-Type": "text/plain",
        })
        with client.open(request, timeout=10) as response:
            if response.status != 200 or response.read(1):
                raise SystemExit("ClickHouse rejected the synthetic snapshots")


def compare(url, route, status, reason="complete", strict=False):
    total = 10000 if route == "/sufficient" else 1000
    flags = (["--strict", "--max-delta-pp", "2", "--max-5xx-pct", "0.1"] if strict else
             ["--deadline-ms", "2000", "--min-within-pct", "99", "--max-delta-pp", "1",
              "--max-5xx-pct", "1"])
    result = subprocess.run([
        "revgate", "compare", "--store", "clickhouse", "--clickhouse-url", url,
        "--clickhouse-metrics-table", "snapshots", "--namespace", "dev",
        "--deployment", "payment-service", "--route", f"GET {route}",
        "--baseline", BASELINE, "--candidate", CANDIDATE,
        "--baseline-pods", "a,b", "--candidate-pods", "c,d",
        "--expected-per-revision", str(total), "--live", "15m",
        "--until", UNTIL.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "--timeout", "10s", "--output", "json", "--ceiling-scope", "both", *flags,
    ], env={
        "PATH": os.environ["PATH"], "REVGATE_CLICKHOUSE_USER": "grafana",
        "REVGATE_CLICKHOUSE_PASSWORD": os.environ["REVGATE_CLICKHOUSE_PASSWORD"],
    }, capture_output=True, timeout=15)
    expected = {"pass": 0, "regression": 1, "inconclusive": 3}[status]
    if result.returncode != expected:
        raise SystemExit(f"{route} returned {result.returncode}, expected {expected}")
    report = json.loads(result.stdout)
    coverage = report["coverage"]
    if (report["status"] != status or report["rate_from"] != "clickhouse"
            or coverage["source"] != "clickhouse" or coverage["traces"] != "not_requested"
            or coverage["reason"] != reason or coverage["baseline_pods"] != 2
            or coverage["candidate_pods"] != 2):
        raise SystemExit(f"{route} unexpected snapshot verdict or coverage")
    if reason == "complete":
        for side in ("baseline", "candidate"):
            if report[side]["observed"] != total or report[side]["http_5xx"] != 0:
                raise SystemExit(f"{route} unexpected {side} counts")
    return report


def main():
    url = sys.argv[1]
    match = re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})", url)
    if not match or int(match[1]) > 65535:
        raise SystemExit("Expected the loopback URL of the temporary ClickHouse instance")
    populate(url, ["/boundary", "/miss", "/missing", "/reset", "/bucket", "/sufficient"])
    for route, status, within, reason in [
        ("/boundary", "pass", 990, "meets_minimum"),
        ("/miss", "regression", 989, "below_minimum"),
        ("/bucket", "inconclusive", None, "missing_deadline_bucket"),
    ]:
        deadline = compare(url, route, status)["deadline"]
        if (deadline["rate_status"] != "pass" or deadline["status"] != status
                or deadline["milliseconds"] != 2000 or deadline["min_within_pct"] != 99
                or deadline["baseline"]["within"] != 1000 or deadline["baseline"]["total"] != 1000
                or deadline["candidate"]["within"] != within or deadline["candidate"]["total"] != 1000
                or deadline["candidate"]["reason"] != reason):
            raise SystemExit(f"{route} unexpected deadline evidence")
        print(f"snapshot {route} {status} ({reason})")
    for route, reason in [("/missing", "missing_series"), ("/reset", "counter_reset")]:
        compare(url, route, "inconclusive", reason)
        print(f"snapshot {route} inconclusive ({reason})")
    for route, status, reason in [
        ("/boundary", "inconclusive", "unresolved"),
        ("/sufficient", "pass", "supported"),
    ]:
        report = compare(url, route, status, strict=True)
        if report["policy"]["confidence"]["reason"] != reason or "deadline" in report:
            raise SystemExit(f"{route} unexpected strict evidence")
        print(f"snapshot {route} strict {status} ({reason})")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, IndexError, TypeError, http.client.HTTPException, subprocess.TimeoutExpired):
        raise SystemExit("Could not load or compare the synthetic snapshots") from None
