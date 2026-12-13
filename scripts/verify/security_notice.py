#!/usr/bin/env python3
import argparse
import datetime
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

SEVERITIES = ("CRITICAL", "HIGH")
LIMIT_DAYS = {("CRITICAL", True): 7, ("HIGH", True): 30, ("CRITICAL", False): 30, ("HIGH", False): 90}
CLOSE_DAYS = {7: 2, 30: 7, 90: 7}
REPEAT_DAYS = 7
SCHEDULES = {"images.yml": ("Images", 3), "security.yml": ("Security", 10)}
DIGEST_WORKFLOW = "security-digest.yml"
LABEL = "security"
LONGEST_MESSAGE = 1900


def instant(text):
    return datetime.datetime.fromisoformat(text.replace("Z", "+00:00"))


def code_scanning_alert(raw):
    return {
        "kind": "code scanning",
        "number": raw["number"],
        "severity": str((raw.get("rule") or {}).get("security_severity_level") or "").upper(),
        "created": instant(raw["created_at"]),
        "fixable": True,
    }


def dependabot_alert(raw):
    return {
        "kind": "Dependabot",
        "number": raw["number"],
        "severity": str((raw.get("security_advisory") or {}).get("severity") or "").upper(),
        "created": instant(raw["created_at"]),
        "fixable": bool((raw.get("security_vulnerability") or {}).get("first_patched_version")),
    }


def limit_of(alert):
    return alert["created"] + datetime.timedelta(days=LIMIT_DAYS[(alert["severity"], alert["fixable"])])


def crossed(moment, since, now):
    return since < moment <= now


def passed_again(limit, since, now):
    if crossed(limit, since, now):
        return True
    step = datetime.timedelta(days=REPEAT_DAYS)
    repeats = (now - limit) // step
    return repeats >= 1 and crossed(limit + repeats * step, since, now)


def digest(alerts, since, now):
    watched = [a for a in alerts if a["severity"] in SEVERITIES]
    found = {
        "open": {severity: sum(1 for a in watched if a["severity"] == severity) for severity in SEVERITIES},
        "lower": len(alerts) - len(watched),
        "overdue": sum(1 for a in watched if limit_of(a) <= now),
        "new": [], "close": [], "past": [], "urgent": [],
    }
    for alert in watched:
        limit = limit_of(alert)
        days = LIMIT_DAYS[(alert["severity"], alert["fixable"])]
        if crossed(alert["created"], since, now):
            found["new"].append(alert)
            if alert["severity"] == "CRITICAL" and alert["fixable"]:
                found["urgent"].append(alert)
        if passed_again(limit, since, now):
            found["past"].append(alert)
        elif crossed(limit - datetime.timedelta(days=CLOSE_DAYS[days]), since, now):
            found["close"].append(alert)
    return found


def stale_schedules(last_runs, now):
    late = []
    for workflow, (name, days) in sorted(SCHEDULES.items()):
        last = last_runs.get(workflow)
        if last is not None and now - last > datetime.timedelta(days=days):
            late.append(f"{name} has not run on its schedule for {(now - last).days} days")
    return late


def counted(alerts):
    parts = [f"{sum(1 for a in alerts if a['severity'] == s)} {s}" for s in SEVERITIES if any(a["severity"] == s for a in alerts)]
    return f"{len(alerts)} ({', '.join(parts)})"


def digest_message(repository, found, late, secrets, monday):
    lines = []
    if found["new"]:
        lines.append(f"New since the last digest: {counted(found['new'])}")
    if found["close"]:
        lines.append(f"Close to the limit: {counted(found['close'])}")
    if found["past"]:
        lines.append(f"Past the limit: {counted(found['past'])}")
    if secrets:
        lines.append(f"New secret scanning alerts: {secrets}")
    lines += late
    if monday and found["lower"]:
        lines.append(f"Open below HIGH: {found['lower']}")
    if not lines:
        return None
    head = (f"Security digest of {repository}: {found['open']['CRITICAL']} CRITICAL and {found['open']['HIGH']} HIGH open, "
            f"{found['overdue']} past the limit.")
    return "\n".join([head] + lines + [f"https://github.com/{repository}/security"])


def urgent_title(alert):
    return f"Security alert: {alert['kind']} alert {alert['number']} is CRITICAL and has a fix"


def urgent_body(repository, alert):
    path = "code-scanning" if alert["kind"] == "code scanning" else "dependabot"
    return (f"https://github.com/{repository}/security/{path}/{alert['number']}\n\n"
            f"Opened by the security digest. `SECURITY.md` gives it until {limit_of(alert).date().isoformat()}.\n")


def scan_message(what, records, run):
    if records is None:
        return f"The scan of {what} failed before it wrote a result.\n{run}"
    lines = [f"The scan of {what} failed."]
    for record in records:
        name = record["image"].split("@", 1)[0]
        if record["error"]:
            lines.append(f"{name}: the scan did not run")
        elif record["blocked"] or record["unused"]:
            parts = []
            if record["blocked"]:
                parts.append(f"{record['blocked']} finding(s) that block")
            if record["unused"]:
                parts.append(f"{record['unused']} exception(s) nothing needs")
            lines.append(f"{name}: {' and '.join(parts)}")
    return "\n".join(lines + [run])


def jobs_message(workflow, needs, run):
    failed = sorted(name for name, job in needs.items() if job.get("result") not in ("success", "skipped"))
    if not failed:
        return None
    return f"The scheduled run of {workflow} failed: {', '.join(failed)}.\n{run}"


def shortened(text):
    if len(text) <= LONGEST_MESSAGE:
        return text
    lines = text.split("\n")
    kept, last = [], lines[-1]
    for line in lines[:-1]:
        if len("\n".join(kept + [line, "...", last])) > LONGEST_MESSAGE:
            break
        kept.append(line)
    return "\n".join(kept + ["...", last])


def send(webhook, text, name):
    if not webhook:
        print(f"security-notice: no webhook for {name}, nothing sent")
        return True
    body = json.dumps({"content": shortened(text), "allowed_mentions": {"parse": []}}).encode()
    request = urllib.request.Request(webhook, data=body, method="POST",
                                     headers={"Content-Type": "application/json", "User-Agent": "security-notice/1"})
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            print(f"security-notice: sent to {name}, status {response.status}")
            return True
    except urllib.error.HTTPError as error:
        print(f"security-notice: {name} answered {error.code}", file=sys.stderr)
    except (urllib.error.URLError, OSError) as error:
        print(f"security-notice: {name} was not reached, {type(error).__name__}", file=sys.stderr)
    return False


def next_link(header):
    for part in header.split(","):
        target, _, relation = part.partition(";")
        if relation.strip() == 'rel="next"':
            return target.strip()[1:-1]
    return None


class GitHub:
    def __init__(self, repository, credential, root="https://api.github.com"):
        self.repository = repository
        self.credential = credential
        self.root = root

    def call(self, path, body=None, credential=None):
        return self.request(f"{self.root}/repos/{self.repository}/{path}", body, credential)[0]

    def request(self, url, body=None, credential=None):
        headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28",
                   "Authorization": f"Bearer {credential or self.credential}", "User-Agent": "security-notice/1"}
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(url, data=data, headers=headers, method="GET" if body is None else "POST")
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response), next_link(response.headers.get("Link", ""))

    def every(self, path, credential=None):
        join = "&" if "?" in path else "?"
        found, url = [], f"{self.root}/repos/{self.repository}/{path}{join}per_page=100"
        while url:
            if not url.startswith(f"{self.root}/"):
                raise ValueError(f"the next page of {path} is outside {self.root}")
            batch, url = self.request(url, credential=credential)
            found += batch
        return found

    def code_scanning(self):
        return [code_scanning_alert(raw) for raw in self.every("code-scanning/alerts?state=open")]

    def dependabot(self):
        return [dependabot_alert(raw) for raw in self.every("dependabot/alerts?state=open")]

    def secrets_since(self, credential, since):
        raw = self.every("secret-scanning/alerts?state=open", credential=credential)
        return sum(1 for alert in raw if instant(alert["created_at"]) > since)

    def last_run(self, workflow, query):
        runs = self.call(f"actions/workflows/{workflow}/runs?per_page=1&{query}").get("workflow_runs", [])
        return instant(runs[0]["created_at"]) if runs else None

    def open_titles(self):
        return {issue["title"] for issue in self.every(f"issues?state=open&labels={LABEL}") if "pull_request" not in issue}

    def open_issue(self, title, body):
        return self.call("issues", {"title": title, "body": body, "labels": [LABEL]})["number"]


def open_once(github, title, body):
    if title in github.open_titles():
        print(f"security-notice: an open issue is already titled: {title}")
        return None
    number = github.open_issue(title, body)
    print(f"security-notice: opened issue {number}")
    return number


def run_scan_failed(github, what, records, run, webhook):
    text = scan_message(what, records, run)
    sent = send(webhook, text, "the alerts channel")
    open_once(github, f"The scan of {what} fails", text + "\n")
    return sent


def run_jobs_failed(github, workflow, needs, run, webhook):
    text = jobs_message(workflow, needs, run)
    if text is None:
        print("security-notice: no job failed, nothing sent")
        return True
    sent = send(webhook, text, "the alerts channel")
    open_once(github, f"The scheduled run of {workflow} fails", text + "\n")
    return sent


def run_digest(github, now, webhooks, secret_reader=None):
    since = github.last_run(DIGEST_WORKFLOW, "status=success") or now - datetime.timedelta(days=1)
    found = digest(github.code_scanning() + github.dependabot(), since, now)
    late = stale_schedules({workflow: github.last_run(workflow, "event=schedule") for workflow in SCHEDULES}, now)
    secrets = github.secrets_since(secret_reader, since) if secret_reader else 0
    ok = True
    for alert in found["urgent"]:
        title = urgent_title(alert)
        ok = send(webhooks.get("alerts"), f"{title}.\n{urgent_body(github.repository, alert).splitlines()[0]}", "the alerts channel") and ok
        open_once(github, title, urgent_body(github.repository, alert))
    if secrets:
        text = f"{secrets} new secret scanning alert(s). Revoke the value first.\nhttps://github.com/{github.repository}/security/secret-scanning"
        ok = send(webhooks.get("alerts"), text, "the alerts channel") and ok
    text = digest_message(github.repository, found, late, secrets, now.weekday() == 0)
    if text is None:
        print(f"security-notice: nothing changed since {since.isoformat()}, no digest sent")
        return ok
    return send(webhooks.get("digest"), text, "the digest channel") and ok


def main(argv):
    parser = argparse.ArgumentParser(prog="security_notice.py")
    commands = parser.add_subparsers(dest="command", required=True)
    scan = commands.add_parser("scan-failed")
    scan.add_argument("--what", required=True)
    scan.add_argument("--result", required=True)
    scan.add_argument("--run", required=True)
    jobs = commands.add_parser("jobs-failed")
    jobs.add_argument("--workflow", required=True)
    jobs.add_argument("--run", required=True)
    commands.add_parser("digest")
    args = parser.parse_args(argv)
    github = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_TOKEN"])
    alerts = os.environ.get("SECURITY_ALERTS_WEBHOOK_URL", "")
    if args.command == "scan-failed":
        records = None
        if os.path.exists(args.result):
            with open(args.result, encoding="utf-8") as handle:
                records = json.load(handle)
        ok = run_scan_failed(github, args.what, records, args.run, alerts)
    elif args.command == "jobs-failed":
        ok = run_jobs_failed(github, args.workflow, json.loads(os.environ["NEEDS"]), args.run, alerts)
    else:
        webhooks = {"alerts": alerts, "digest": os.environ.get("SECURITY_DIGEST_WEBHOOK_URL", "")}
        ok = run_digest(github, datetime.datetime.now(datetime.timezone.utc), webhooks,
                        os.environ.get("SECURITY_SECRET_ALERTS_TOKEN") or None)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main(sys.argv[1:])
