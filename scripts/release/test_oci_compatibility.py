import copy
import unittest

import oci_compatibility
from test_dev_identity import deployment


class OciCompatibilityTest(unittest.TestCase):
    def setUp(self):
        workload = deployment()
        workload["apiVersion"] = "apps/v1"
        workload["metadata"]["namespace"] = "dev"
        workload["spec"]["template"]["spec"]["containers"][0]["image"] = "payment-service@sha256:" + "a" * 64
        role = {
            "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "Role",
            "metadata": {"name": "payment-service", "namespace": "dev"},
            "rules": [{"apiGroups": [""], "resources": ["configmaps"], "verbs": ["get"]}],
        }
        self.names = ["payment-service"]
        self.expected = [workload, role]
        self.actual = copy.deepcopy(self.expected)

    def rejected(self):
        with self.assertRaises(ValueError):
            oci_compatibility.compare(self.expected, self.actual, self.names)

    def test_same_objects_in_another_order_pass_twice(self):
        self.actual.reverse()
        for _ in range(2):
            oci_compatibility.compare(self.expected, self.actual, self.names)

    def test_missing_role(self):
        self.actual.pop()
        self.rejected()

    def test_duplicate_resource_on_either_side(self):
        for objects in (self.expected, self.actual):
            objects.append(copy.deepcopy(objects[-1]))
            self.rejected()
            objects.pop()

    def test_different_image_digest(self):
        self.actual[0]["spec"]["template"]["spec"]["containers"][0]["image"] = "payment-service@sha256:" + "b" * 64
        self.rejected()

    def test_wider_permissions(self):
        self.actual[1]["rules"][0]["verbs"].append("update")
        self.rejected()

    def test_same_invalid_identity_on_both_sides(self):
        for objects in (self.expected, self.actual):
            objects[0]["spec"]["template"]["spec"]["serviceAccountName"] = "default"
        self.rejected()

    def test_missing_service_cannot_shrink_the_comparison(self):
        with self.assertRaisesRegex(ValueError, "wallet-service"):
            oci_compatibility.inventory(["payment-service", "wallet-service", "shop-server"], ["payment-service"])

    def test_no_extra_deployment_even_when_both_sides_agree(self):
        for objects in (self.expected, self.actual):
            extra = copy.deepcopy(objects[0])
            extra["metadata"]["name"] = "unexpected"
            extra["spec"]["template"]["spec"]["serviceAccountName"] = "unexpected"
            extra["spec"]["template"]["spec"]["containers"][0]["name"] = "unexpected"
            objects.append(extra)
        self.rejected()

    def test_docker_children_only_receive_client_settings(self):
        from unittest.mock import patch
        with patch.dict("os.environ", {"PATH": "/bin", "DOCKER_CONTEXT": "local", "UNRELATED": "unused"}, clear=True):
            self.assertEqual(oci_compatibility.docker_env(), {"PATH": "/bin", "DOCKER_CONTEXT": "local"})

    def test_only_staged_input_is_readable(self):
        import tempfile
        from pathlib import Path

        with tempfile.TemporaryDirectory() as parent:
            root = Path(parent) / "input"
            root.mkdir(mode=0o700)
            private = Path(parent) / "private"
            private.touch(mode=0o600)
            (root / "link").symlink_to(private)
            values = root / "values.yaml"
            values.touch(mode=0o600)
            oci_compatibility.readable(root)
            self.assertTrue(root.stat().st_mode & 0o001)
            self.assertTrue(values.stat().st_mode & 0o004)
            self.assertEqual(private.stat().st_mode & 0o077, 0)
            self.assertEqual(root.parent.stat().st_mode & 0o077, 0)
