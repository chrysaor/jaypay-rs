from copy import deepcopy
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import gitops_parity


class GitopsParityTest(unittest.TestCase):
    def setUp(self):
        self.rules = [
            {"apiVersion": "argoproj.io/v1alpha1", "kind": "AppProject",
             "metadata": {"name": "dev", "namespace": "argocd"},
             "spec": {"sourceRepos": ["https://current.invalid"], "destinations": [{"namespace": "dev"}]}},
            {"apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet",
             "metadata": {"name": "dev", "namespace": "argocd"},
             "spec": {"template": {"spec": {"syncPolicy": {"automated": {"prune": True, "selfHeal": True}}}}}},
        ]
        self.files = ["dev/charts.yaml", "dev/service.yaml", "dev/service/wallet.yaml",
                      "dev/service/payment.yaml", "platform/service/other.yaml", "dev/service/hints.txt"]

    def test_document_order_and_retries_do_not_change_the_result(self):
        candidate = deepcopy(self.rules[::-1])
        for _ in range(2):
            gitops_parity.compare(self.rules, candidate)

    def test_a_different_repository_reports_the_path_without_values(self):
        candidate = deepcopy(self.rules)
        candidate[0]["spec"]["sourceRepos"][0] = "https://candidate.invalid"
        with self.assertRaisesRegex(ValueError, "sourceRepos") as error:
            gitops_parity.compare(self.rules, candidate)
        self.assertNotIn(".invalid", str(error.exception))

    def test_automated_sync_detects_changed_values_and_types(self):
        for value in (False, 1):
            candidate = deepcopy(self.rules)
            candidate[1]["spec"]["template"]["spec"]["syncPolicy"]["automated"]["prune"] = value
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "prune"):
                gitops_parity.compare(self.rules, candidate)

    def test_missing_extra_and_duplicate_resources_fail(self):
        extra = deepcopy(self.rules[0])
        extra["metadata"]["name"] = "other"
        for changed in (self.rules[:1], self.rules + [extra], self.rules + [self.rules[0]]):
            for left, right in ((self.rules, changed), (changed, self.rules)):
                with self.assertRaises(ValueError):
                    gitops_parity.compare(left, right)

    def test_only_applications_of_the_selected_environment_are_listed(self):
        self.assertEqual(gitops_parity.inventory(self.files, "dev"), ["dev-payment", "dev-wallet"])

    def test_incomplete_or_ambiguous_inventory_fails(self):
        duplicate = self.files + ["dev/dependency.yaml", "dev/dependency/payment.yaml"]
        for files in (self.files[1:], self.files[:1] + self.files[2:], self.files[:2], duplicate):
            with self.subTest(files=files), self.assertRaises(ValueError):
                gitops_parity.inventory(files, "dev")

    def test_review_rejects_missing_added_or_moved_workloads_even_with_the_same_name(self):
        files = self.files + ["dev/dependency.yaml"]
        self.assertEqual(gitops_parity.application_paths(files, "dev"),
                         {"dev-payment": "deploy/charts/service", "dev-wallet": "deploy/charts/service"})
        gitops_parity.compare_inventory(files, list(reversed(files)), "dev")
        without = [path for path in files if path != "dev/service/wallet.yaml"]
        for candidate in (without, files + ["dev/service/other.yaml"],
                          without + ["dev/dependency/wallet.yaml"]):
            with self.subTest(files=candidate), self.assertRaisesRegex(ValueError, "application paths"):
                gitops_parity.compare_inventory(files, candidate, "dev")

    def test_a_commented_separator_cannot_hide_an_additional_manifest(self):
        pair = "kind: AppProject\n---\nkind: ApplicationSet\n"
        gitops_parity.check_documents(pair)
        for suffix in ("--- # extra\nkind: Secret\n", "---\nkind: Secret\n", "...\n"):
            with self.assertRaises(ValueError):
                gitops_parity.check_documents(pair + suffix)

    def test_a_tag_object_cannot_stand_in_for_the_requested_commit(self):
        proposed = "a" * 40
        resolved = "b" * 40
        with patch.dict(os.environ, PARITY_REPO="local", PARITY_CANDIDATE=proposed), \
                patch.object(gitops_parity, "snapshot", return_value=(resolved, self.files)):
            with self.assertRaisesRegex(ValueError, "PARITY_CANDIDATE"):
                gitops_parity.main()

    def test_local_replacement_cannot_hide_a_new_application(self):
        with tempfile.TemporaryDirectory() as repo:
            def git(*args):
                return subprocess.check_output(["git", "-C", repo, "-c", "user.name=Test", "-c",
                                                "user.email=test@example.invalid", "-c", "commit.gpgsign=false",
                                                *args], text=True).strip()

            git("init", "--quiet", "--initial-branch=main")
            git("commit", "--allow-empty", "-qm", "base")
            path = "dev/service/new.yaml"
            (Path(repo) / path).parent.mkdir(parents=True)
            (Path(repo) / path).touch()
            git("add", path)
            git("commit", "-qm", "proposal")
            proposed = git("rev-parse", "HEAD")
            git("replace", proposed, "HEAD^")
            self.assertEqual(gitops_parity.snapshot(repo, proposed), (proposed, [path]))
