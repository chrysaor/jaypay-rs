from copy import deepcopy
import unittest

from set_stage import stage


class ExistingSet(unittest.TestCase):
    def setUp(self):
        self.commit = "b" * 40
        self.inputs = [{"git": {"revision": self.commit, "repoURL": "source", "files": [{"path": "dev/" + path}]}}
                       for path in ("charts.yaml", "admission-policy/pods.yaml")]
        self.obj = {"metadata": {"name": "dev"},
                    "spec": {"syncPolicy": {"applicationsSync": "create-update"},
                             "generators": [{"matrix": {"generators": self.inputs}}]}}

    def current(self):
        return stage(self.obj, "dev", "source", self.commit, "main")

    def test_retries_preserve_the_extent_of_the_set(self):
        self.assertEqual(self.current(), "policy")
        self.inputs[1]["git"]["files"][0]["path"] = "dev/*/*.yaml"
        self.assertEqual(self.current(), "pinned")
        for item in self.inputs:
            item["git"]["revision"] = "main"
        self.assertEqual(self.current(), "tracking")

    def test_never_guess_the_stage_of_an_unrecognized_set(self):
        original = deepcopy(self.obj)
        for mutate in (lambda: self.obj["metadata"].update(deletionTimestamp="now"),
                       lambda: self.obj["spec"].pop("syncPolicy"),
                       lambda: self.inputs[0]["git"].update(repoURL="other"),
                       lambda: self.inputs[1]["git"].update(revision="main"),
                       lambda: self.inputs[1]["git"]["files"].append({"path": "dev/*/*.yaml"}),
                       lambda: self.inputs[0]["git"]["files"][0].update(exclude=True)):
            self.obj = deepcopy(original)
            self.inputs = self.obj["spec"]["generators"][0]["matrix"]["generators"]
            mutate()
            with self.assertRaises(ValueError):
                self.current()
