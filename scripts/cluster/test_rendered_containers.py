import unittest

import rendered_containers


def workload(kind, name, container, image, policy="Never"):
    return {"kind": kind, "metadata": {"name": name}, "spec": {"template": {"spec": {"containers": [
        {"name": container, "image": image, "imagePullPolicy": policy}]}}}}


class RenderedContainers(unittest.TestCase):
    def test_a_second_process_of_a_service_is_the_image_of_the_service_and_is_named_once(self):
        manifests = [
            workload("Deployment", "wallet-service", "wallet-service", "localhost/jaypay-rs-wallet-service:working-tree"),
            workload("Deployment", "wallet-service-jobs", "wallet-service", "localhost/jaypay-rs-wallet-service:working-tree"),
            workload("Deployment", "money-service", "money-service", "localhost/jaypay-rs-money-service:working-tree"),
            workload("StatefulSet", "postgres", "postgres", "postgres:18", "IfNotPresent"),
        ]

        self.assertEqual(rendered_containers.containers("Deployment", manifests), [
            ("wallet-service", "localhost/jaypay-rs-wallet-service:working-tree", "Never"),
            ("money-service", "localhost/jaypay-rs-money-service:working-tree", "Never"),
        ])

    def test_a_workload_without_a_pull_policy_has_an_empty_one(self):
        manifest = workload("StatefulSet", "postgres", "postgres", "postgres:18")
        del manifest["spec"]["template"]["spec"]["containers"][0]["imagePullPolicy"]

        self.assertEqual(rendered_containers.containers("StatefulSet", [manifest]), [("postgres", "postgres:18", "")])


if __name__ == "__main__":
    unittest.main()
