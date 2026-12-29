import json
import unittest
from copy import deepcopy
from pathlib import Path

from operator_rehearsal import validate, verify_chart, verify_render


VALUES = Path(__file__).resolve().parents[2] / "deploy/examples/trivy-operator/values.json"


class OperatorRehearsal(unittest.TestCase):
    def test_only_reviewed_chart_and_render(self):
        for verify in (verify_chart, verify_render):
            for content in (b"", b"unreviewed", b"kind: ClusterRole\n"):
                with self.subTest(verify=verify.__name__, content=content):
                    self.assertRaises(ValueError, verify, content)

    def test_rehearsal_stays_inactive_and_scoped(self):
        settings = json.loads(VALUES.read_text())
        validate(settings)
        for path, value in (
            ("rbac.create", True),
            ("automountServiceAccountToken", True),
            ("operator.replicas", 1),
            ("operator.accessGlobalSecretsAndServiceAccount", True),
            ("targetNamespaces", ""),
            ("targetNamespaces", "dev,prod"),
            ("operator.scanJobsConcurrentLimit", 2),
            ("trivyOperator.scanJobAutomountServiceAccountToken", False),
            ("trivyOperator.scanJobAutomountServiceAccountToken", "true"),
            ("image.tag", settings["image"]["tag"].split("@")[0]),
            ("trivy.image.tag", settings["trivy"]["image"]["tag"].split("@")[0]),
        ):
            with self.subTest(path=path, value=value):
                changed = deepcopy(settings)
                *parents, field = path.split(".")
                section = changed
                for parent in parents:
                    section = section[parent]
                section[field] = value
                self.assertRaises(ValueError, validate, changed)
        validate(settings)
