import unittest

import pod_restarts


def pod(namespace, name, containers, init=()):
    return {"metadata": {"namespace": namespace, "name": name},
            "status": {"containerStatuses": list(containers), "initContainerStatuses": list(init)}}


def container(name, count, last=None):
    return {"name": name, "restartCount": count, "lastState": {"terminated": last} if last else {}}


class PodRestarts(unittest.TestCase):
    def test_a_cluster_without_a_restart_names_nothing(self):
        pods = {"items": [pod("platform", "grafana-0", [container("grafana", 0)]), {"metadata": {"namespace": "x", "name": "pending"}}]}

        self.assertEqual(pod_restarts.restarts(pods), [])

    def test_a_restarted_container_is_named_with_the_reason_of_its_last_exit(self):
        last = {"reason": "Error", "exitCode": 1, "startedAt": "2026-12-03T12:11:08Z", "finishedAt": "2026-12-03T12:11:09Z"}
        pods = {"items": [pod("platform", "otel-collector-gx86w", [container("otel-collector", 2, last)])]}

        lines = [pod_restarts.line(entry) for entry in pod_restarts.restarts(pods)]

        self.assertEqual(lines, ["platform otel-collector-gx86w otel-collector restarted 2 times, last exit Error with code 1, "
                                 "ran from 2026-12-03T12:11:08Z to 2026-12-03T12:11:09Z"])

    def test_a_container_killed_for_its_memory_says_so(self):
        pods = {"items": [pod("development", "money-service-1", [container("money-service", 1, {"reason": "OOMKilled", "exitCode": 137})])]}

        self.assertEqual(pod_restarts.line(pod_restarts.restarts(pods)[0]),
                         "development money-service-1 money-service restarted once, last exit OOMKilled with code 137")

    def test_a_restart_whose_last_state_is_gone_is_still_named(self):
        pods = {"items": [pod("staging", "a", [container("a", 3)])]}

        self.assertEqual(pod_restarts.line(pod_restarts.restarts(pods)[0]),
                         "staging a a restarted 3 times, the reason of the last exit is not kept")

    def test_init_containers_count_and_the_order_is_by_namespace_pod_and_container(self):
        pods = {"items": [
            pod("staging", "b", [container("main", 1)], init=[container("init", 1)]),
            pod("development", "z", [container("main", 1)]),
        ]}

        names = [(entry["namespace"], entry["pod"], entry["container"]) for entry in pod_restarts.restarts(pods)]

        self.assertEqual(names, [("development", "z", "main"), ("staging", "b", "init"), ("staging", "b", "main")])


if __name__ == "__main__":
    unittest.main()
