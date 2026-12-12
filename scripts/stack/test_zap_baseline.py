import io
import json
import os
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from types import SimpleNamespace

import zap_baseline

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
SITES = {"web": "http://localhost:8090", "admin": "http://localhost:8091"}


def accepted(rule="10038", risk="Medium", sites=("web",), reason="the reason why this finding stays on the site"):
    return {"rule": rule, "name": "A rule", "risk": risk, "sites": list(sites), "reason": reason}


def alert(rule, risk, *uris, name="A rule"):
    return {"pluginid": rule, "name": name, "riskcode": str(risk), "instances": [{"uri": uri} for uri in uris]}


def report(*alerts):
    return {"site": [{"@name": "http://localhost:8090", "alerts": list(alerts)}]}


class ReadBaselineTest(unittest.TestCase):
    def problems(self, document):
        return zap_baseline.read_baseline(json.dumps(document))[2]

    def test_the_file_of_the_repository_is_valid(self):
        with open(os.path.join(ROOT, "zap-baseline.json"), encoding="utf-8") as handle:
            sites, _, problems = zap_baseline.read_baseline(handle.read())
        self.assertEqual(problems, [])
        self.assertTrue(sites)

    def test_a_valid_entry_has_no_problem(self):
        self.assertEqual(self.problems({"sites": SITES, "accepted": [accepted()]}), [])

    def test_refuses_a_file_without_sites(self):
        self.assertEqual(self.problems({"accepted": []}), ["sites: needs an object of a name and a URL per site"])

    def test_refuses_a_site_outside_the_local_stack(self):
        problems = self.problems({"sites": {"web": "https://example.com"}})
        self.assertEqual(problems, ["site web: https://example.com is not a URL of the local stack, http://localhost:<port>"])

    def test_refuses_an_entry_without_a_reason_or_with_an_unknown_field(self):
        entry = accepted()
        del entry["reason"]
        entry["expires"] = "2027-01-01"
        problems = self.problems({"sites": SITES, "accepted": [entry]})
        self.assertEqual(len(problems), 1)
        self.assertIn("missing ['reason'], unknown ['expires']", problems[0])

    def test_refuses_a_short_reason_an_unknown_site_an_unknown_risk_and_a_rule_twice(self):
        problems = self.problems({"sites": SITES, "accepted": [
            accepted(reason="because"),
            accepted(rule="10020", sites=("shop",)),
            accepted(rule="10021", risk="Severe"),
            accepted(rule="10021"),
        ]})
        self.assertEqual(problems, [
            "accepted rule 10038: the reason says why the finding stays",
            "accepted rule 10020: shop is not a site of the file",
            "accepted rule 10021: risk Severe is not one of Informational, Low, Medium, High",
            "accepted rule 10021: is listed twice, list every site in one entry",
        ])

    def test_refuses_a_rule_that_is_not_a_number(self):
        problems = self.problems({"sites": SITES, "accepted": [accepted(rule="10038-1")]})
        self.assertEqual(problems, ["accepted rule 10038-1: a rule is the number ZAP gives it"])


class FindingsTest(unittest.TestCase):
    def test_joins_the_alerts_of_a_rule_and_keeps_its_highest_risk(self):
        found = zap_baseline.findings(report(
            alert("10038", 1, "http://localhost:8090/b", name="Low name"),
            alert("10038", 2, "http://localhost:8090/a", name="Medium name"),
            alert("10027", 0, "http://localhost:8090/a"),
        ))
        self.assertEqual(found, [
            {"rule": "10038", "name": "Medium name", "risk": "Medium",
             "uris": ["http://localhost:8090/a", "http://localhost:8090/b"]},
            {"rule": "10027", "name": "A rule", "risk": "Informational", "uris": ["http://localhost:8090/a"]},
        ])


class DecideTest(unittest.TestCase):
    def finding(self, rule, risk):
        return {"rule": rule, "name": "A rule", "risk": risk, "uris": []}

    def test_a_finding_that_is_not_accepted_blocks_even_when_informational(self):
        blocking, kept, _ = zap_baseline.decide("web", [self.finding("10027", "Informational")], [])
        self.assertEqual(([finding["rule"] for finding in blocking], kept), (["10027"], []))

    def test_an_accepted_rule_holds_only_for_its_sites(self):
        found = [self.finding("10038", "Medium")]
        self.assertEqual(zap_baseline.decide("web", found, [accepted()])[:2], ([], found))
        self.assertEqual(zap_baseline.decide("admin", found, [accepted()])[:2], (found, []))

    def test_a_finding_above_the_accepted_risk_blocks(self):
        found = [self.finding("10038", "High")]
        self.assertEqual(zap_baseline.decide("web", found, [accepted(risk="Medium")])[0], found)

    def test_names_an_accepted_rule_the_scan_did_not_find(self):
        self.assertEqual(zap_baseline.decide("web", [], [accepted()])[2], ["10038"])


class ScanTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = directory.name
        self.out = os.path.join(self.root, "reports")
        self.baseline = os.path.join(self.root, "zap-baseline.json")
        with open(self.baseline, "w", encoding="utf-8") as handle:
            json.dump({"sites": SITES, "accepted": [accepted()]}, handle)
        self.commands = []
        self.addCleanup(os.environ.pop, "GITHUB_STEP_SUMMARY", None)
        os.environ.pop("GITHUB_STEP_SUMMARY", None)

    def run_scan(self, reports, exits=None, sites=()):
        exits = exits or {}

        def run(command):
            self.commands.append(command)
            name = command[command.index("-J") + 1].removesuffix(".json")
            if name in reports:
                with open(os.path.join(self.out, f"{name}.json"), "w", encoding="utf-8") as handle:
                    json.dump(reports[name], handle)
            return subprocess.CompletedProcess(command, exits.get(name, 0))

        args = SimpleNamespace(zap="zap@sha256:digest", baseline=self.baseline, out=self.out, sites=list(sites))
        output, errors = io.StringIO(), io.StringIO()
        with redirect_stdout(output), redirect_stderr(errors):
            code = zap_baseline.scan(args, run)
        return code, output.getvalue(), errors.getvalue()

    def test_passes_when_every_finding_is_accepted_and_writes_the_summary(self):
        code, output, _ = self.run_scan({"web": report(alert("10038", 2, "http://localhost:8090/")), "admin": report()})
        self.assertEqual(code, 0)
        self.assertIn("accepted 10038 Medium A rule", output)
        self.assertIn("pass, 0 accepted findings", output)
        with open(os.path.join(self.out, "summary.md"), encoding="utf-8") as handle:
            self.assertIn("## web http://localhost:8090", handle.read())

    def test_fails_on_a_finding_that_is_not_accepted_and_names_its_site(self):
        code, output, errors = self.run_scan({"web": report(), "admin": report(alert("10038", 2, "http://localhost:8091/"))})
        self.assertEqual(code, 1)
        self.assertIn("FAIL 10038 Medium A rule, not accepted for admin", output)
        self.assertIn("ZAP baseline failed on admin.", errors)

    def test_fails_when_zap_wrote_no_report_or_stopped_with_an_error(self):
        code, output, errors = self.run_scan({"admin": report()}, exits={"web": 3, "admin": 3})
        self.assertEqual(code, 1)
        self.assertIn("FAIL ZAP wrote no report, exit 3", output)
        self.assertIn("FAIL ZAP stopped with exit 3", output)
        self.assertIn("failed on web, admin.", errors)

    def test_does_not_read_the_report_of_an_earlier_run(self):
        os.makedirs(self.out)
        with open(os.path.join(self.out, "web.json"), "w", encoding="utf-8") as handle:
            json.dump(report(), handle)
        code, output, _ = self.run_scan({}, exits={"web": 3}, sites=["web"])
        self.assertEqual(code, 1)
        self.assertIn("FAIL ZAP wrote no report, exit 3", output)

    def test_runs_the_pinned_image_on_the_host_network_without_failing_on_warnings(self):
        self.run_scan({"web": report()}, sites=["web"])
        self.assertEqual(len(self.commands), 1)
        command = self.commands[0]
        self.assertEqual(command[:7], ["docker", "run", "--rm", "--network", "host", "-v", f"{self.out}:/zap/wrk:rw"])
        self.assertEqual(command[7:11], ["zap@sha256:digest", "zap-baseline.py", "-t", "http://localhost:8090"])
        self.assertIn("-I", command)

    def test_refuses_a_site_the_file_does_not_name(self):
        code, _, errors = self.run_scan({}, sites=["shop"])
        self.assertEqual((code, self.commands), (2, []))
        self.assertIn("shop is not a site of", errors)

    def test_writes_the_result_to_the_step_summary_of_a_workflow(self):
        summary = os.path.join(self.root, "summary")
        os.environ["GITHUB_STEP_SUMMARY"] = summary
        self.run_scan({"web": report(), "admin": report()})
        with open(summary, encoding="utf-8") as handle:
            self.assertIn("# ZAP baseline scan", handle.read())


if __name__ == "__main__":
    unittest.main()
