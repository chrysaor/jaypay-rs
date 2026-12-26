#!/usr/bin/env python3
import unittest

import database_connections


def postgres(args=None):
    container = {"name": "postgres"}
    if args is not None:
        container["args"] = args
    return {"kind": "StatefulSet", "metadata": {"name": "postgres"},
            "spec": {"replicas": 1, "template": {"spec": {"containers": [container]}}}}


def service(name, env=None, replicas=1):
    values = {"DATABASE_URL": f"postgres://jaypay@postgres:5432/{name}"} if env is None else env
    return {"kind": "Deployment", "metadata": {"name": name},
            "spec": {"replicas": replicas,
                     "template": {"spec": {"containers": [{"name": name, "env": [{"name": key, "value": value}
                                                                                 for key, value in values.items()]}]}}}}


def keycloak(size="10"):
    return {"kind": "StatefulSet", "metadata": {"name": "keycloak"},
            "spec": {"replicas": 1, "template": {"spec": {"containers": [
                {"name": "keycloak", "env": [{"name": "KC_DB_POOL_MAX_SIZE", "value": size}]}]}}}}


def cron_job(name, database):
    return {"kind": "CronJob", "metadata": {"name": name},
            "spec": {"jobTemplate": {"spec": {"template": {"spec": {"containers": [
                {"name": name, "env": [{"name": "DATABASE_URL", "value": f"postgres://jaypay@postgres:5432/{database}"}]}]}}}}}}


class MaxConnections(unittest.TestCase):
    def test_reads_the_setting_from_the_arguments(self):
        self.assertEqual(database_connections.max_connections(["-c", "max_connections=200"]), 200)

    def test_is_the_default_of_postgresql_without_the_setting(self):
        self.assertEqual(database_connections.max_connections([]), 100)
        self.assertEqual(database_connections.max_connections(["-c", "shared_buffers=64MB"]), 100)


class Problems(unittest.TestCase):
    def test_a_cron_job_holds_the_one_connection_of_its_one_pod(self):
        manifests = [postgres(["-c", "max_connections=100", "-c", "jit=off"]), service("query"), cron_job("query-forget", "query")]

        self.assertEqual(database_connections.held(manifests), {"query": 20, "query-forget": 1})

    def test_seven_services_and_keycloak_fit_in_200(self):
        manifests = [postgres(["-c", "max_connections=200", "-c", "jit=off"]), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(database_connections.problems(manifests), [])

    def test_a_rollout_runs_the_old_and_the_new_pod_of_a_service_together(self):
        manifests = [postgres(["-c", "max_connections=150", "-c", "jit=off"]), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(database_connections.problems(manifests), [
            "postgres: max_connections is 150, and 8 workloads can hold 150 connections while a rollout runs "
            "the old and the new pod of a service together, which leaves none of the 3 that PostgreSQL keeps for a superuser"])

    def test_the_default_of_postgresql_is_too_small_for_the_stack(self):
        manifests = [postgres(["-c", "jit=off"]), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(len(database_connections.problems(manifests)), 1)

    def test_a_service_counts_with_the_pool_size_it_sets_and_with_its_replicas(self):
        manifests = [postgres(["-c", "max_connections=100", "-c", "jit=off"]),
                     service("small", {"DATABASE_URL": "postgres://jaypay@postgres:5432/small", "DATABASE_POOL_SIZE": "4"}),
                     service("wide", replicas=3)]

        self.assertEqual(database_connections.held(manifests), {"small": 8, "wide": 40})
        self.assertEqual(database_connections.problems(manifests), [])

    def test_the_three_processes_of_the_jobs_fit_with_one_pod_each_and_not_with_two(self):
        def stack(replicas):
            jobs = [service(f"{name}-jobs", {"DATABASE_URL": f"postgres://jaypay@postgres:5432/{name}", "DATABASE_POOL_SIZE": "2"}, replicas)
                    for name in ("payment", "remittance", "wallet")]
            money = service("money-service", {"DATABASE_URL": "postgres://money@postgres:5432/money", "DATABASE_RECONCILIATION_POOL_SIZE": "3"})
            once = [{"kind": "Job", "metadata": {"name": name}, "spec": {"template": {"spec": {"containers": [
                {"name": name, "env": [{"name": "DATABASE_URL", "value": "postgres://money@postgres:5432/money"}]}]}}}}
                for name in ("money-bootstrap", "money-migrate")]
            return [postgres(["-c", "max_connections=200", "-c", "jit=off"]), keycloak(), money] + once + jobs + [service(f"s{n}") for n in range(7)]

        self.assertEqual(sum(database_connections.held(stack(1)).values()), 192)
        self.assertEqual(database_connections.problems(stack(1)), [])
        self.assertEqual(database_connections.problems(stack(2)), [
            "postgres: max_connections is 200, and 14 workloads can hold 198 connections while a rollout runs "
            "the old and the new pod of a service together, which leaves 2 of the 3 that PostgreSQL keeps for a superuser"])

    def test_a_service_counts_the_pool_it_keeps_for_the_reconciliation_too(self):
        manifests = [postgres(["-c", "max_connections=100", "-c", "jit=off"]),
                     service("money", {"DATABASE_URL": "postgres://jaypay@postgres:5432/money",
                                       "DATABASE_RECONCILIATION_POOL_SIZE": "2"}, replicas=2)]

        self.assertEqual(database_connections.held(manifests), {"money": 36})

    def test_money_service_counts_the_connection_of_the_repair_outside_its_pool_in_every_pod(self):
        manifests = [postgres(["-c", "max_connections=100", "-c", "jit=off"]), service("money-service", replicas=2)]

        self.assertEqual(database_connections.held(manifests), {"money-service": 33})

    def test_a_service_without_a_database_and_a_database_elsewhere_do_not_count(self):
        manifests = [postgres(["-c", "max_connections=20", "-c", "jit=off"]), service("plain", {"KAFKA": "kafka:9092"}),
                     service("away", {"DATABASE_URL": "postgres://jaypay@aurora.example:5432/away"})]

        self.assertEqual(database_connections.held(manifests), {})
        self.assertEqual(database_connections.problems(manifests), [])

    def test_a_container_whose_environment_is_rendered_as_null_does_not_count(self):
        bare = service("bare")
        bare["spec"]["template"]["spec"]["containers"][0]["env"] = None

        self.assertEqual(database_connections.held([postgres(), bare]), {})

    def test_a_job_counts_the_one_connection_it_holds_and_no_surge(self):
        job = service("money-migrate", replicas=1)
        job["kind"] = "Job"
        del job["spec"]["replicas"]

        self.assertEqual(database_connections.held([postgres(), job]), {"money-migrate": 1})

    def test_an_environment_without_postgres_has_nothing_to_check(self):
        self.assertEqual(database_connections.problems([service("s")]), [])


class Compose(unittest.TestCase):
    def test_compose_counts_like_the_cluster(self):
        services = {"postgres": {"command": ["-c", "max_connections=150", "-c", "jit=off"]},
                    "keycloak": {"environment": {"KC_DB_POOL_MAX_SIZE": "10"}}}
        services.update({f"s{n}": {"environment": {"DATABASE_URL": f"postgres://jaypay@postgres:5432/s{n}"}}
                         for n in range(7)})

        self.assertEqual(len(database_connections.compose_problems(services)), 1)
        services["postgres"]["command"] = ["-c", "max_connections=200", "-c", "jit=off"]
        self.assertEqual(database_connections.compose_problems(services), [])

    def test_compose_counts_the_connection_of_the_repair_of_money_service(self):
        services = {"postgres": {"command": ["-c", "max_connections=24", "-c", "jit=off"]},
                    "money-service": {"environment": {"DATABASE_URL": "postgres://jaypay@postgres:5432/money"}}}

        self.assertEqual(len(database_connections.compose_problems(services)), 1)
        services["postgres"]["command"] = ["-c", "max_connections=25", "-c", "jit=off"]
        self.assertEqual(database_connections.compose_problems(services), [])


    def test_compose_counts_one_connection_for_a_service_that_runs_once(self):
        services = {"postgres": {"command": ["-c", "max_connections=200", "-c", "jit=off"]},
                    "money-bootstrap": {"restart": "no",
                                        "environment": {"DATABASE_URL": "postgres://jaypay@postgres:5432/money"}},
                    "money-migrate": {"restart": "no",
                                      "environment": {"DATABASE_URL": "postgres://money_migrator@postgres:5432/money"}}}

        self.assertEqual(database_connections.compose_held(services), {"money-bootstrap": 1, "money-migrate": 1})


class Jit(unittest.TestCase):
    def test_a_database_of_the_cluster_that_compiles_queries_is_a_problem(self):
        self.assertEqual(database_connections.problems([postgres(["-c", "max_connections=200"]), service("s")]),
                         ["postgres: runs with JIT, and a backend that compiled one query keeps its memory, add -c jit=off"])
        self.assertEqual(database_connections.problems([postgres(["-c", "max_connections=200", "-c", "jit=on"]), service("s")]),
                         ["postgres: runs with JIT, and a backend that compiled one query keeps its memory, add -c jit=off"])

    def test_a_database_without_jit_is_no_problem(self):
        self.assertEqual(database_connections.problems([postgres(["-c", "max_connections=200", "-c", "jit=off"]), service("s")]), [])

    def test_compose_is_checked_like_the_cluster(self):
        services = {"postgres": {"command": ["-c", "max_connections=200"]},
                    "s": {"environment": {"DATABASE_URL": "postgres://jaypay@postgres:5432/s"}}}

        self.assertEqual(len(database_connections.compose_problems(services)), 1)
        services["postgres"]["command"] += ["-c", "jit=off"]
        self.assertEqual(database_connections.compose_problems(services), [])


if __name__ == "__main__":
    unittest.main()
