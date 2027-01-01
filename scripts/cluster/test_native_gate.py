from copy import deepcopy
import json
import subprocess
import unittest
from unittest.mock import patch

import native_gate
from native_gate import admission_policy as rules


def pair(rule):
    name = rules.name("dev", rule)
    policy = {"kind": rules.POLICY, "metadata": {"name": name},
              "spec": {"failurePolicy": "Fail", "matchConstraints": {"resourceRules": [deepcopy(rules.POD_RULE)]},
                       "validations": [{"expression": "checked", "message": rule}]}}
    binding = {"kind": rules.BINDING, "metadata": {"name": name},
               "spec": {"policyName": name, "validationActions": ["Deny", "Audit"],
                        "matchResources": {"namespaceSelector": {"matchLabels": {rules.NAMESPACE_LABEL: "dev"}}}}}
    return policy, binding


class NativeGateTest(unittest.TestCase):
    def setUp(self):
        self.desired = [item for rule in rules.RULES for item in pair(rule)]
        self.live = deepcopy(self.desired)
        for item in self.live:
            if item["kind"] == rules.POLICY:
                item["metadata"]["generation"] = 2
                item["status"] = {"observedGeneration": 2, "typeChecking": {}}
                match = item["spec"]["matchConstraints"]
                match["namespaceSelector"] = {}
                match["resourceRules"][0]["scope"] = "*"
            else:
                match = item["spec"]["matchResources"]
            match.update(matchPolicy="Equivalent", objectSelector={})
        self.probes = []
        self.override = {}
        fake = patch.object(native_gate.subprocess, "run", side_effect=self.kubectl)
        fake.start()
        self.addCleanup(fake.stop)

    def kubectl(self, command, **kwargs):
        self.assertEqual(command[:3], ["kubectl", "--context", "lab"])
        if "--dry-run=client" in command:
            return subprocess.CompletedProcess(command, 0, "\n".join(map(json.dumps, self.desired)), "")
        if "get" in command:
            return subprocess.CompletedProcess(command, 0, json.dumps({"items": self.live}), "")
        self.assertIn("create", command)
        self.assertIn("--dry-run=server", command)
        pod = json.loads(kwargs["input"])
        self.assertEqual(pod["metadata"]["namespace"], "dev")
        self.probes.append(pod)
        if len(self.probes) in self.override:
            return subprocess.CompletedProcess(command, *self.override[len(self.probes)])
        violations = rules.broken_rules(pod["spec"])
        if not violations:
            return subprocess.CompletedProcess(command, 0, "accepted", "")
        name = rules.name("dev", violations[0])
        return subprocess.CompletedProcess(command, 1, "",
                                           f"ValidatingAdmissionPolicy '{name}' with binding '{name}' denied request: invalid")

    def test_live_defaults_and_all_four_refusals(self):
        native_gate.check("lab", "dev")
        self.assertEqual([rules.broken_rules(p["spec"]) for p in self.probes],
                         [[], ["pinned-image"], ["non-root"], ["memory-limit"], ["non-root"]])
        self.assertTrue(self.probes[-1]["spec"]["containers"][0]["securityContext"]["allowPrivilegeEscalation"])

    def test_missing_changed_deleting_or_stale_rules_stop_before_probes(self):
        for mutate in (lambda rows: rows.pop(),
                       lambda rows: rows[0]["spec"]["validations"][0].update(expression="exception"),
                       lambda rows: rows[0]["spec"].update(failurePolicy="Ignore"),
                       lambda rows: rows[1]["spec"].update(validationActions=["Warn", "Audit"]),
                       lambda rows: rows[1]["spec"]["matchResources"].update(namespaceSelector={}),
                       lambda rows: rows[1]["spec"]["matchResources"].update(objectSelector={"matchLabels": {"test": "only"}}),
                       lambda rows: rows[0]["status"].update(observedGeneration=1),
                       lambda rows: rows[0]["status"]["typeChecking"].update(expressionWarnings=[{}]),
                       lambda rows: rows[1]["metadata"].update(deletionTimestamp="now")):
            original = deepcopy(self.live)
            mutate(self.live)
            with self.assertRaises(ValueError):
                native_gate.check("lab", "dev")
            self.assertEqual(self.probes, [])
            self.live = original

    def test_an_unrelated_error_or_warning_never_proves_enforcement(self):
        for probe, response in ((1, (1, "", "no permission")), (2, (0, "", "warning")), (3, (1, "", "timeout")),
                                (4, (1, "", "webhook 'jaypay-dev-memory-limit' denied request")),
                                (5, (0, "accepted", ""))):
            with self.subTest(probe=probe):
                self.probes.clear()
                self.override = {probe: response}
                with self.assertRaises(ValueError):
                    native_gate.check("lab", "dev")
