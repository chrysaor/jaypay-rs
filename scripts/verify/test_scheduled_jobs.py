#!/usr/bin/env python3
import copy
import os
import tempfile
import unittest

import scheduled_jobs

LIB = ("pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);\n"
       "pub const FORGET_AFTER_THE_HOUR: Duration = Duration::from_secs(5 * 60);\n")
IMAGE = "ghcr.io/chrysaor/jaypay-rs-money-query-service:v0.23.0"


def service(here="false", image=IMAGE):
    env = [] if here is None else [{"name": scheduled_jobs.HERE, "value": here}]
    return {"kind": "Deployment", "metadata": {"name": "money-query-service"},
            "spec": {"template": {"spec": {"containers": [{"image": image, "env": env}]}}}}


def cron_job():
    return {"kind": "CronJob", "metadata": {"name": "money-query-service-forget-handled-recharges"},
            "spec": {"schedule": "5 * * * *", "timeZone": "Etc/UTC", "concurrencyPolicy": "Forbid",
                     "jobTemplate": {"spec": {"template": {"spec": {
                         "serviceAccountName": "money-query-service", "automountServiceAccountToken": False,
                         "containers": [{"image": IMAGE, "args": ["forget-handled-recharges"]}]}}}}}}


def changed(change):
    manifest = cron_job()
    change(manifest)
    return manifest


def pod_of(manifest):
    return manifest["spec"]["jobTemplate"]["spec"]["template"]["spec"]


class Problems(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.write(LIB)

    def write(self, lib):
        path = os.path.join(self.root.name, "backend", "services", "money-query-service", "src", "lib.rs")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(lib)

    def problems(self, manifests):
        return scheduled_jobs.problems(self.root.name, "local", manifests)

    def test_a_cron_job_on_the_schedule_of_the_code_beside_a_service_that_leaves_the_job_to_it_is_no_problem(self):
        self.assertEqual(self.problems([service(), cron_job()]), [])

    def test_an_environment_without_the_service_and_without_the_cron_job_is_no_problem(self):
        self.assertEqual(self.problems([]), [])

    def test_a_service_that_starts_the_job_by_itself_and_has_no_cron_job_is_no_problem(self):
        self.assertEqual(self.problems([service("true")]), [])
        self.assertEqual(self.problems([service(None)]), [])

    def test_a_schedule_at_another_minute_than_the_offset_of_the_code_is_a_problem(self):
        found = self.problems([service(), changed(lambda manifest: manifest["spec"].update(schedule="15 * * * *"))])

        self.assertEqual(len(found), 1, found)
        self.assertIn("15 * * * *", found[0])
        self.assertIn("FORGET_AFTER_THE_HOUR", found[0])

    def test_a_code_that_changes_its_period_or_its_offset_no_longer_agrees_with_the_chart(self):
        self.write(LIB.replace("5 * 60", "10 * 60"))
        self.assertEqual(len(self.problems([service(), cron_job()])), 1)
        self.write(LIB.replace("60 * 60", "30 * 60"))
        self.assertEqual(len(self.problems([service(), cron_job()])), 1)

    def test_a_schedule_that_is_not_one_minute_of_every_hour_is_a_problem(self):
        for schedule in ("5 */2 * * *", "*/5 * * * *", "5 3 * * *", "@hourly", "65 * * * *"):
            found = self.problems([service(), changed(lambda manifest: manifest["spec"].update(schedule=schedule))])
            self.assertEqual(len(found), 1, (schedule, found))

    def test_a_constant_the_code_no_longer_has_is_a_problem(self):
        self.write("pub const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);\n")

        found = self.problems([service(), cron_job()])

        self.assertEqual(len(found), 1, found)
        self.assertIn("FORGET_AFTER_THE_HOUR", found[0])

    def test_a_cron_job_in_another_time_zone_than_utc_is_a_problem(self):
        self.assertEqual(len(self.problems([service(), changed(lambda manifest: manifest["spec"].update(timeZone="Asia/Kolkata"))])), 1)
        self.assertEqual(len(self.problems([service(), changed(lambda manifest: manifest["spec"].pop("timeZone"))])), 1)

    def test_a_cron_job_that_may_run_twice_at_once_is_a_problem(self):
        found = self.problems([service(), changed(lambda manifest: manifest["spec"].update(concurrencyPolicy="Allow"))])

        self.assertEqual(len(found), 1, found)
        self.assertIn("Forbid", found[0])

    def test_a_job_the_code_does_not_name_is_a_problem(self):
        found = self.problems([service(), changed(lambda manifest: pod_of(manifest)["containers"][0].update(args=["forget"]))])

        self.assertEqual(len(found), 1, found)
        self.assertIn("runs forget of money-query-service", found[0])

    def test_a_token_for_the_kubernetes_api_that_the_job_does_not_use_is_a_problem(self):
        mounted = changed(lambda manifest: pod_of(manifest).pop("automountServiceAccountToken"))
        projected = changed(lambda manifest: pod_of(manifest).update(volumes=[
            {"name": "kube-api", "projected": {"sources": [{"serviceAccountToken": {"path": "token"}}]}}]))
        for_a_callee = changed(lambda manifest: pod_of(manifest).update(volumes=[
            {"name": "service-tokens", "projected": {"sources": [{"serviceAccountToken": {"audience": "money-service", "path": "money-service"}}]}}]))

        self.assertEqual(len(self.problems([service(), mounted])), 1)
        self.assertEqual(len(self.problems([service(), projected])), 1)
        self.assertEqual(len(self.problems([service(), for_a_callee])), 1)

    def test_a_cron_job_on_another_image_than_its_service_is_a_problem(self):
        found = self.problems([service(image=IMAGE.replace("0.23.0", "0.22.0")), cron_job()])

        self.assertEqual(len(found), 1, found)
        self.assertIn("image", found[0])

    def test_a_service_that_also_starts_the_job_by_itself_is_a_problem(self):
        for here in ("true", None):
            found = self.problems([service(here), cron_job()])
            self.assertEqual(len(found), 1, (here, found))
            self.assertIn(scheduled_jobs.HERE, found[0])

    def test_a_service_that_leaves_the_job_to_a_cron_job_that_is_not_there_is_a_problem(self):
        found = self.problems([service("false")])

        self.assertEqual(len(found), 1, found)
        self.assertIn("nothing starts", found[0])

    def test_a_cron_job_without_its_service_is_a_problem(self):
        self.assertEqual(len(self.problems([cron_job()])), 1)


class Compose(unittest.TestCase):
    def test_a_service_of_compose_starts_the_job_by_itself_since_no_cron_job_runs_there(self):
        said = {"money-query-service": {"environment": {scheduled_jobs.HERE: "true"}}}
        silent = {"money-query-service": {"environment": {}}}
        apart = copy.deepcopy(said)
        apart["money-query-service"]["environment"][scheduled_jobs.HERE] = "false"

        self.assertEqual(scheduled_jobs.compose_problems(said), [])
        self.assertEqual(scheduled_jobs.compose_problems({}), [])
        self.assertEqual(len(scheduled_jobs.compose_problems(silent)), 1)
        self.assertEqual(len(scheduled_jobs.compose_problems(apart)), 1)


if __name__ == "__main__":
    unittest.main()
