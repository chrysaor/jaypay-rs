import contextlib
import datetime
import http.server
import io
import json
import threading
import unittest

import security_notice

UTC = datetime.timezone.utc
NOW = datetime.datetime(2026, 12, 15, 22, 30, tzinfo=UTC)
SINCE = NOW - datetime.timedelta(days=1)
REPOSITORY = "someone/shop"
RUN = "https://github.com/someone/shop/actions/runs/1"


def alert(number, severity, days_old, fixable=True, kind="Dependabot"):
    return {"kind": kind, "number": number, "severity": severity, "fixable": fixable,
            "created": NOW - datetime.timedelta(days=days_old, hours=1)}


class Channel:
    def __init__(self, status=204):
        received = self.received = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                received.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
                self.send_response(status)
                self.end_headers()

            def log_message(self, *arguments):
                pass

        self.server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        self.address = f"http://127.0.0.1:{self.server.server_port}/hook"
        threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    def texts(self):
        return [message["content"] for message in self.received]


class Api:
    def __init__(self, pages, link_host=None):
        asked = self.asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                asked.append(self.path)
                if "page=" in self.path.replace("per_page=", ""):
                    self.send_response(400)
                    self.end_headers()
                    return
                cursor = self.path.split("after=")[1] if "after=" in self.path else "0"
                index = int(cursor)
                body = json.dumps(pages[index]).encode()
                self.send_response(200)
                if index + 1 < len(pages):
                    base = self.path.split("&after=")[0]
                    host = link_host or self.headers["Host"]
                    self.send_header("Link", f'<http://{host}{base}&after={index + 1}>; rel="next", '
                                             f'<http://{host}{base}>; rel="first"')
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *arguments):
                pass

        self.server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        self.root = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class Repository:
    repository = REPOSITORY

    def __init__(self, alerts=(), last_digest=SINCE, schedules=None, titles=(), secrets=0):
        self.alerts = list(alerts)
        self.last_digest = last_digest
        self.schedules = schedules or {}
        self.titles = set(titles)
        self.opened = []
        self.secrets = secrets

    def code_scanning(self):
        return [a for a in self.alerts if a["kind"] == "code scanning"]

    def dependabot(self):
        return [a for a in self.alerts if a["kind"] == "Dependabot"]

    def secrets_since(self, credential, since):
        return self.secrets

    def last_run(self, workflow, query):
        return self.last_digest if workflow == security_notice.DIGEST_WORKFLOW else self.schedules.get(workflow)

    def open_titles(self):
        return self.titles

    def open_issue(self, title, body):
        self.opened.append((title, body))
        self.titles.add(title)
        return len(self.opened)


class RawAlertsTest(unittest.TestCase):
    def test_a_code_scanning_alert_has_the_severity_of_its_rule_and_counts_as_fixable(self):
        raw = {"number": 4, "created_at": "2026-12-15T01:00:00Z", "rule": {"security_severity_level": "high"}}
        self.assertEqual(security_notice.code_scanning_alert(raw), {
            "kind": "code scanning", "number": 4, "severity": "HIGH", "fixable": True,
            "created": datetime.datetime(2026, 12, 15, 1, tzinfo=UTC)})

    def test_a_dependabot_alert_is_fixable_when_a_patched_version_exists(self):
        raw = {"number": 9, "created_at": "2026-12-15T01:00:00Z", "security_advisory": {"severity": "critical"},
               "security_vulnerability": {"first_patched_version": {"identifier": "2.0.1"}}}
        self.assertTrue(security_notice.dependabot_alert(raw)["fixable"])
        raw["security_vulnerability"]["first_patched_version"] = None
        without = security_notice.dependabot_alert(raw)
        self.assertEqual((without["severity"], without["fixable"]), ("CRITICAL", False))

    def test_a_rule_without_a_security_severity_is_below_high(self):
        raw = {"number": 4, "created_at": "2026-12-15T01:00:00Z", "rule": {"security_severity_level": None}}
        self.assertNotIn(security_notice.code_scanning_alert(raw)["severity"], security_notice.SEVERITIES)


class DigestTest(unittest.TestCase):
    def numbers(self, found, part):
        return [a["number"] for a in found[part]]

    def test_an_alert_is_new_once_and_silent_until_it_is_close_to_its_limit(self):
        seen = {}
        for age in range(0, 9):
            found = security_notice.digest([alert(1, "CRITICAL", age)], SINCE, NOW)
            seen[age] = [part for part in ("new", "close", "past") if found[part]]
        self.assertEqual(seen, {0: ["new"], 1: [], 2: [], 3: [], 4: [], 5: ["close"], 6: [], 7: ["past"], 8: []})

    def test_an_alert_past_its_limit_comes_back_every_seven_days(self):
        days = [age for age in range(8, 30) if security_notice.digest([alert(1, "CRITICAL", age)], SINCE, NOW)["past"]]
        self.assertEqual(days, [14, 21, 28])

    def test_the_limit_follows_the_severity_and_whether_a_fix_exists(self):
        past = {}
        for name, severity, fixable in (("critical", "CRITICAL", True), ("high", "HIGH", True),
                                        ("critical without a fix", "CRITICAL", False), ("high without a fix", "HIGH", False)):
            past[name] = [age for age in range(0, 95) if security_notice.digest([alert(1, severity, age, fixable)], SINCE, NOW)["past"]][0]
        self.assertEqual(past, {"critical": 7, "high": 30, "critical without a fix": 30, "high without a fix": 90})

    def test_only_a_new_critical_alert_with_a_fix_is_urgent(self):
        alerts = [alert(1, "CRITICAL", 0), alert(2, "CRITICAL", 0, fixable=False), alert(3, "HIGH", 0), alert(4, "CRITICAL", 3)]
        found = security_notice.digest(alerts, SINCE, NOW)
        self.assertEqual(self.numbers(found, "urgent"), [1])
        self.assertEqual(self.numbers(found, "new"), [1, 2, 3])

    def test_the_counts_are_of_everything_open_and_lower_severities_are_one_number(self):
        alerts = [alert(1, "CRITICAL", 40), alert(2, "HIGH", 3), alert(3, "HIGH", 50), alert(4, "MEDIUM", 0), alert(5, "", 0)]
        found = security_notice.digest(alerts, SINCE, NOW)
        self.assertEqual((found["open"], found["lower"], found["overdue"]), ({"CRITICAL": 1, "HIGH": 2}, 2, 2))

    def test_a_digest_that_was_missed_is_covered_by_the_next(self):
        found = security_notice.digest([alert(1, "HIGH", 2)], NOW - datetime.timedelta(days=3), NOW)
        self.assertEqual(self.numbers(found, "new"), [1])


class MessageTest(unittest.TestCase):
    def test_nothing_new_gives_no_message(self):
        found = security_notice.digest([alert(1, "HIGH", 3), alert(2, "MEDIUM", 0)], SINCE, NOW)
        self.assertIsNone(security_notice.digest_message(REPOSITORY, found, [], 0, False))

    def test_the_digest_opens_with_the_open_counts_and_holds_counts_and_one_link(self):
        found = security_notice.digest([alert(1, "CRITICAL", 0), alert(2, "HIGH", 0), alert(3, "HIGH", 30), alert(4, "LOW", 9)], SINCE, NOW)
        text = security_notice.digest_message(REPOSITORY, found, ["Images has not run on its schedule for 4 days"], 0, True)
        self.assertEqual(text.split("\n"), [
            "Security digest of someone/shop: 1 CRITICAL and 2 HIGH open, 1 past the limit.",
            "New since the last digest: 2 (1 CRITICAL, 1 HIGH)",
            "Past the limit: 1 (1 HIGH)",
            "Images has not run on its schedule for 4 days",
            "Open below HIGH: 1",
            "https://github.com/someone/shop/security",
        ])

    def test_lower_severities_are_counted_on_a_monday_only(self):
        found = security_notice.digest([alert(4, "LOW", 9)], SINCE, NOW)
        self.assertIsNone(security_notice.digest_message(REPOSITORY, found, [], 0, False))
        self.assertIn("Open below HIGH: 1", security_notice.digest_message(REPOSITORY, found, [], 0, True))

    def test_a_failed_scan_names_each_image_with_counts_and_no_finding(self):
        records = [{"image": "ghcr.io/someone/shop-api:1.2.0", "blocked": 2, "unused": 0, "error": False},
                   {"image": "ghcr.io/someone/shop-web:1.2.0", "blocked": 0, "unused": 0, "error": False},
                   {"image": "postgres:18@sha256:abc", "blocked": 0, "unused": 1, "error": False},
                   {"image": "redis:8", "blocked": 0, "unused": 0, "error": True}]
        self.assertEqual(security_notice.scan_message("the images of the newest release", records, RUN).split("\n"), [
            "The scan of the images of the newest release failed.",
            "ghcr.io/someone/shop-api:1.2.0: 2 finding(s) that block",
            "postgres:18: 1 exception(s) nothing needs",
            "redis:8: the scan did not run",
            RUN,
        ])

    def test_a_scan_without_a_result_file_still_gives_a_message(self):
        self.assertIn("before it wrote a result", security_notice.scan_message("the third-party images", None, RUN))

    def test_failed_jobs_are_named_and_skipped_ones_are_not(self):
        needs = {"codeql": {"result": "failure"}, "trivy": {"result": "cancelled"}, "npm": {"result": "skipped"}, "gitleaks": {"result": "success"}}
        self.assertEqual(security_notice.jobs_message("Security", needs, RUN), f"The scheduled run of Security failed: codeql, trivy.\n{RUN}")
        self.assertIsNone(security_notice.jobs_message("Security", {"npm": {"result": "success"}}, RUN))

    def test_a_long_message_is_cut_and_keeps_its_link(self):
        records = [{"image": f"registry.example/image-{n}:1", "blocked": 1, "unused": 0, "error": False} for n in range(200)]
        text = security_notice.shortened(security_notice.scan_message("many images", records, RUN))
        self.assertLessEqual(len(text), security_notice.LONGEST_MESSAGE)
        self.assertEqual(text.split("\n")[-2:], ["...", RUN])

    def test_a_schedule_is_late_after_its_days_and_one_that_never_ran_is_not_named(self):
        runs = {"images.yml": NOW - datetime.timedelta(days=4), "security.yml": NOW - datetime.timedelta(days=8)}
        self.assertEqual(security_notice.stale_schedules(runs, NOW), ["Images has not run on its schedule for 4 days"])
        self.assertEqual(security_notice.stale_schedules({"images.yml": None}, NOW), [])


class RunTest(unittest.TestCase):
    def setUp(self):
        self.alerts, self.digest = Channel(), Channel()
        self.addCleanup(self.alerts.close)
        self.addCleanup(self.digest.close)
        self.webhooks = {"alerts": self.alerts.address, "digest": self.digest.address}
        quiet = contextlib.ExitStack()
        self.addCleanup(quiet.close)
        quiet.enter_context(contextlib.redirect_stdout(io.StringIO()))
        quiet.enter_context(contextlib.redirect_stderr(io.StringIO()))

    def test_a_planted_finding_reaches_the_digest_channel(self):
        repository = Repository([alert(7, "HIGH", 0)])
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks))
        self.assertEqual(len(self.digest.received), 1)
        self.assertIn("New since the last digest: 1 (1 HIGH)", self.digest.texts()[0])
        self.assertEqual(self.digest.received[0]["allowed_mentions"], {"parse": []})
        self.assertEqual((self.alerts.received, repository.opened), ([], []))

    def test_a_run_with_nothing_new_sends_nothing(self):
        repository = Repository([alert(7, "HIGH", 3), alert(8, "CRITICAL", 2, kind="code scanning")])
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks))
        self.assertEqual((self.digest.received, self.alerts.received, repository.opened), ([], [], []))

    def test_a_new_critical_alert_with_a_fix_goes_to_both_channels_and_opens_one_issue(self):
        repository = Repository([alert(7, "CRITICAL", 0)])
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks))
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks))
        self.assertEqual(len(self.alerts.received), 2)
        self.assertEqual(self.alerts.texts()[0].split("\n"), [
            "Security alert: Dependabot alert 7 is CRITICAL and has a fix.",
            "https://github.com/someone/shop/security/dependabot/7"])
        self.assertEqual([title for title, _ in repository.opened], ["Security alert: Dependabot alert 7 is CRITICAL and has a fix"])
        self.assertIn("until 2026-12-22", repository.opened[0][1])

    def test_new_secret_alerts_are_a_count_and_a_link(self):
        repository = Repository(secrets=2)
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks, secret_reader="reader"))
        self.assertEqual(self.alerts.texts(), [
            "2 new secret scanning alert(s). Revoke the value first.\nhttps://github.com/someone/shop/security/secret-scanning"])
        self.assertIn("New secret scanning alerts: 2", self.digest.texts()[0])

    def test_without_a_reader_secret_alerts_are_not_read(self):
        repository = Repository(secrets=2)
        self.assertTrue(security_notice.run_digest(repository, NOW, self.webhooks))
        self.assertEqual((self.alerts.received, self.digest.received), ([], []))

    def test_the_first_digest_looks_back_one_day(self):
        repository = Repository([alert(7, "HIGH", 0), alert(8, "HIGH", 2)], last_digest=None)
        security_notice.run_digest(repository, NOW, self.webhooks)
        self.assertIn("New since the last digest: 1 (1 HIGH)", self.digest.texts()[0])

    def test_a_late_schedule_is_sent_while_it_is_late(self):
        repository = Repository(schedules={"images.yml": NOW - datetime.timedelta(days=5)})
        security_notice.run_digest(repository, NOW, self.webhooks)
        self.assertIn("Images has not run on its schedule for 5 days", self.digest.texts()[0])

    def test_a_failed_scan_sends_one_message_and_opens_its_issue_once(self):
        repository = Repository()
        records = [{"image": "ghcr.io/someone/shop-api:1.2.0", "blocked": 1, "unused": 0, "error": False}]
        for _ in range(2):
            self.assertTrue(security_notice.run_scan_failed(repository, "the images of the newest release", records, RUN, self.alerts.address))
        self.assertEqual(len(self.alerts.received), 2)
        self.assertEqual([title for title, _ in repository.opened], ["The scan of the images of the newest release fails"])
        self.assertIn(RUN, repository.opened[0][1])

    def test_without_a_webhook_nothing_is_sent_and_the_issue_is_still_opened(self):
        repository = Repository()
        self.assertTrue(security_notice.run_scan_failed(repository, "the third-party images", None, RUN, ""))
        self.assertEqual(len(repository.opened), 1)

    def test_a_channel_that_refuses_fails_the_run(self):
        refusing = Channel(status=404)
        self.addCleanup(refusing.close)
        self.assertFalse(security_notice.run_scan_failed(Repository(), "the third-party images", None, RUN, refusing.address))
        self.assertFalse(security_notice.run_digest(Repository([alert(7, "HIGH", 0)]), NOW, {"digest": refusing.address}))

    def test_failed_jobs_of_a_scheduled_run_are_sent_and_a_run_without_one_sends_nothing(self):
        repository = Repository()
        self.assertTrue(security_notice.run_jobs_failed(repository, "Security", {"trivy": {"result": "failure"}}, RUN, self.alerts.address))
        self.assertTrue(security_notice.run_jobs_failed(repository, "Security", {"trivy": {"result": "success"}}, RUN, self.alerts.address))
        self.assertEqual(self.alerts.texts(), [f"The scheduled run of Security failed: trivy.\n{RUN}"])
        self.assertEqual([title for title, _ in repository.opened], ["The scheduled run of Security fails"])


class GitHubListsTest(unittest.TestCase):
    def test_a_list_follows_the_next_link_and_never_asks_for_a_page_number(self):
        api = Api([[{"n": 1}, {"n": 2}], [{"n": 3}], [{"n": 4}]])
        self.addCleanup(api.close)
        github = security_notice.GitHub(REPOSITORY, "credential-" + str(id(api)), root=api.root)
        self.assertEqual([item["n"] for item in github.every("dependabot/alerts?state=open")], [1, 2, 3, 4])
        self.assertEqual(len(api.asked), 3)
        self.assertTrue(all("per_page=100" in path for path in api.asked))

    def test_a_next_link_to_another_host_is_not_followed(self):
        api = Api([[{"n": 1}], [{"n": 2}]], link_host="elsewhere.example")
        self.addCleanup(api.close)
        github = security_notice.GitHub(REPOSITORY, "credential-" + str(id(api)), root=api.root)
        with self.assertRaises(ValueError):
            github.every("dependabot/alerts?state=open")
        self.assertEqual(len(api.asked), 1)

    def test_a_list_of_one_page_asks_once(self):
        api = Api([[{"n": 1}]])
        self.addCleanup(api.close)
        github = security_notice.GitHub(REPOSITORY, "credential-" + str(id(api)), root=api.root)
        self.assertEqual(github.every("issues?state=open"), [{"n": 1}])
        self.assertEqual(len(api.asked), 1)


if __name__ == "__main__":
    unittest.main()
