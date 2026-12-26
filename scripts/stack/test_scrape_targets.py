import os
import re
import unittest

from scrape_targets import verdict

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def read(*words):
    with open(os.path.join(ROOT, *words)) as file:
        return file.read()


def listed(script, name):
    return re.search(rf"^{name}=\(([^)]*)\)", script, re.MULTILINE).group(1).split()


def target(service, health="up", port=9080, namespace=None, job="jaypay"):
    labels = {"job": job, "service": service} | ({"namespace": namespace} if namespace else {})
    return {"labels": labels, "scrapeUrl": f"http://{service}:{port}/metrics", "health": health, "lastError": "" if health == "up" else "refused"}


class ScrapeTargets(unittest.TestCase):
    def test_the_smoke_expects_every_process_that_prometheus_scrapes_on_the_management_port(self):
        scraped = re.findall(r"^\s+- ([a-z-]+):9080$", read("infra", "docker", "prometheus", "prometheus.yml"), re.MULTILINE)
        script = read("scripts", "stack", "smoke.sh")

        self.assertEqual(sorted(listed(script, "services") + listed(script, "jobs")), sorted(scraped))

    def test_each_expected_process_is_up_once(self):
        targets = [target("wallet-service"), target("wallet-service-jobs"), target("gateway", port=19001, job="gateway")]

        self.assertEqual(verdict(targets, 9080, "", ["wallet-service", "wallet-service-jobs"]), (True, "2 of 2 targets up on port 9080, expected 2"))

    def test_a_process_that_takes_the_place_of_another_is_named(self):
        passed, said = verdict([target("wallet-service"), target("stranger")], 9080, "", ["wallet-service", "wallet-service-jobs"])

        self.assertFalse(passed)
        self.assertEqual(said, "2 of 2 targets up on port 9080, expected 2, not scraped: wallet-service-jobs, not expected: stranger")

    def test_a_process_that_is_down_or_scraped_on_another_port_or_twice_is_named(self):
        for targets, found in (
            ([target("wallet-service", health="down")], "down: wallet-service (refused)"),
            ([target("wallet-service", port=8080)], "scraped elsewhere: http://wallet-service:8080/metrics"),
            ([target("wallet-service"), target("wallet-service")], "scraped twice: wallet-service"),
        ):
            with self.subTest(found):
                passed, said = verdict(targets, 9080, "", ["wallet-service"])
                self.assertFalse(passed)
                self.assertIn(found, said)

    def test_the_processes_of_another_namespace_are_left_out(self):
        targets = [target("wallet-service", namespace="local"), target("wallet-service", namespace="dev", health="down")]

        self.assertTrue(verdict(targets, 9080, "local", ["wallet-service"])[0])


if __name__ == "__main__":
    unittest.main()
