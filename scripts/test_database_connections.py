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


class MaxConnections(unittest.TestCase):
    def test_reads_the_setting_from_the_arguments(self):
        self.assertEqual(database_connections.max_connections(["-c", "max_connections=200"]), 200)

    def test_is_the_default_of_postgresql_without_the_setting(self):
        self.assertEqual(database_connections.max_connections([]), 100)
        self.assertEqual(database_connections.max_connections(["-c", "shared_buffers=64MB"]), 100)


class Problems(unittest.TestCase):
    def test_seven_services_and_keycloak_fit_in_200(self):
        manifests = [postgres(["-c", "max_connections=200"]), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(database_connections.problems(manifests), [])

    def test_a_rollout_runs_the_old_and_the_new_pod_of_a_service_together(self):
        manifests = [postgres(["-c", "max_connections=150"]), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(database_connections.problems(manifests), [
            "postgres: max_connections is 150, and 8 workloads can hold 150 connections while a rollout runs "
            "the old and the new pod of a service together, which leaves none of the 3 that PostgreSQL keeps for a superuser"])

    def test_the_default_of_postgresql_is_too_small_for_the_stack(self):
        manifests = [postgres(), keycloak()] + [service(f"s{n}") for n in range(7)]

        self.assertEqual(len(database_connections.problems(manifests)), 1)

    def test_a_service_counts_with_the_pool_size_it_sets_and_with_its_replicas(self):
        manifests = [postgres(["-c", "max_connections=100"]),
                     service("small", {"DATABASE_URL": "postgres://jaypay@postgres:5432/small", "DATABASE_POOL_SIZE": "4"}),
                     service("wide", replicas=3)]

        self.assertEqual(database_connections.held(manifests), {"small": 8, "wide": 40})
        self.assertEqual(database_connections.problems(manifests), [])

    def test_a_service_without_a_database_and_a_database_elsewhere_do_not_count(self):
        manifests = [postgres(["-c", "max_connections=20"]), service("plain", {"KAFKA": "kafka:9092"}),
                     service("away", {"DATABASE_URL": "postgres://jaypay@aurora.example:5432/away"})]

        self.assertEqual(database_connections.held(manifests), {})
        self.assertEqual(database_connections.problems(manifests), [])

    def test_a_container_whose_environment_is_rendered_as_null_does_not_count(self):
        bare = service("bare")
        bare["spec"]["template"]["spec"]["containers"][0]["env"] = None

        self.assertEqual(database_connections.held([postgres(), bare]), {})

    def test_an_environment_without_postgres_has_nothing_to_check(self):
        self.assertEqual(database_connections.problems([service("s")]), [])


class Compose(unittest.TestCase):
    def test_compose_counts_like_the_cluster(self):
        services = {"postgres": {"command": ["-c", "max_connections=150"]},
                    "keycloak": {"environment": {"KC_DB_POOL_MAX_SIZE": "10"}}}
        services.update({f"s{n}": {"environment": {"DATABASE_URL": f"postgres://jaypay@postgres:5432/s{n}"}}
                         for n in range(7)})

        self.assertEqual(len(database_connections.compose_problems(services)), 1)
        services["postgres"]["command"] = ["-c", "max_connections=200"]
        self.assertEqual(database_connections.compose_problems(services), [])


if __name__ == "__main__":
    unittest.main()
