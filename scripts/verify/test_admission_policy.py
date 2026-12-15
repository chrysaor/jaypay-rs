import copy
import unittest

import admission_policy

IMAGE = "busybox:1.38.0-musl@sha256:" + "a" * 64


def policy(namespace, rule):
    return {"apiVersion": "admissionregistration.k8s.io/v1", "kind": admission_policy.POLICY,
            "metadata": {"name": admission_policy.name(namespace, rule)},
            "spec": {"failurePolicy": "Fail", "matchConstraints": {"resourceRules": [copy.deepcopy(admission_policy.POD_RULE)]},
                     "validations": [{"expression": "true", "message": "a rule"}]}}


def binding(namespace, rule, actions):
    return {"apiVersion": "admissionregistration.k8s.io/v1", "kind": admission_policy.BINDING,
            "metadata": {"name": admission_policy.name(namespace, rule)},
            "spec": {"policyName": admission_policy.name(namespace, rule), "validationActions": list(actions),
                     "matchResources": {"namespaceSelector": {"matchLabels": {admission_policy.NAMESPACE_LABEL: namespace}}}}}


def project(namespace):
    return {"kind": "AppProject", "metadata": {"name": namespace},
            "spec": {"clusterResourceWhitelist": admission_policy.allowed_cluster_resources(namespace)}}


def environment(namespace, actions=("Warn", "Audit")):
    return [project(namespace)] + [made(namespace, rule) for rule in admission_policy.RULES
                                   for made in (policy, lambda n, r: binding(n, r, actions))]


def find(manifests, kind, name):
    return next(manifest for manifest in manifests if manifest["kind"] == kind and manifest["metadata"]["name"] == name)


class RenderedPoliciesTest(unittest.TestCase):
    def test_an_environment_with_a_policy_and_a_binding_for_each_rule_has_no_problem(self):
        self.assertEqual([], admission_policy.problems("local", environment("local")))

    def test_a_rule_without_its_policy_is_a_problem(self):
        manifests = [manifest for manifest in environment("local")
                     if (manifest["kind"], manifest["metadata"]["name"]) != (admission_policy.POLICY, "jaypay-local-memory-limit")]

        self.assertEqual(["no ValidatingAdmissionPolicy jaypay-local-memory-limit"], admission_policy.problems("local", manifests))

    def test_a_rule_without_its_binding_is_a_problem(self):
        manifests = [manifest for manifest in environment("local")
                     if (manifest["kind"], manifest["metadata"]["name"]) != (admission_policy.BINDING, "jaypay-local-non-root")]

        self.assertEqual(["no ValidatingAdmissionPolicyBinding jaypay-local-non-root"], admission_policy.problems("local", manifests))

    def test_a_policy_named_for_another_namespace_is_a_problem(self):
        manifests = environment("local") + [policy("dev", "non-root")]

        self.assertEqual(["the ValidatingAdmissionPolicy jaypay-dev-non-root is not one of the rules of local"],
                         admission_policy.problems("local", manifests))

    def test_a_binding_that_selects_another_namespace_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.BINDING, "jaypay-local-pinned-image")["spec"]["matchResources"]["namespaceSelector"] = {
            "matchLabels": {admission_policy.NAMESPACE_LABEL: "dev"}}

        self.assertEqual(["the binding jaypay-local-pinned-image must select the namespace local and nothing else"],
                         admission_policy.problems("local", manifests))

    def test_a_binding_without_a_namespace_selector_is_a_problem(self):
        manifests = environment("local")
        del find(manifests, admission_policy.BINDING, "jaypay-local-pinned-image")["spec"]["matchResources"]

        self.assertEqual(["the binding jaypay-local-pinned-image must select the namespace local and nothing else"],
                         admission_policy.problems("local", manifests))

    def test_a_binding_of_another_policy_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.BINDING, "jaypay-local-non-root")["spec"]["policyName"] = "jaypay-local-memory-limit"

        self.assertEqual(["the binding jaypay-local-non-root binds jaypay-local-memory-limit"], admission_policy.problems("local", manifests))

    def test_deny_and_warn_together_are_a_problem(self):
        self.assertEqual(
            [f"the binding jaypay-local-{rule} has the actions ['Deny', 'Warn'], which must be Deny, Warn or Audit without Deny and Warn together"
             for rule in admission_policy.RULES],
            admission_policy.problems("local", environment("local", ("Deny", "Warn"))))

    def test_no_action_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.BINDING, "jaypay-local-non-root")["spec"]["validationActions"] = []

        self.assertEqual(["the binding jaypay-local-non-root has the actions [], which must be Deny, Warn or Audit without Deny and Warn together"],
                         admission_policy.problems("local", manifests))

    def test_deny_and_audit_have_no_problem(self):
        self.assertEqual([], admission_policy.problems("local", environment("local", ("Deny", "Audit"))))

    def test_a_policy_that_does_not_see_ephemeral_containers_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.POLICY, "jaypay-local-pinned-image")["spec"]["matchConstraints"]["resourceRules"][0]["resources"] = ["pods"]

        self.assertEqual(["the policy jaypay-local-pinned-image must match the creation and the update of pods and pods/ephemeralcontainers"],
                         admission_policy.problems("local", manifests))

    def test_a_policy_that_ignores_its_own_errors_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.POLICY, "jaypay-local-pinned-image")["spec"]["failurePolicy"] = "Ignore"

        self.assertEqual(["the policy jaypay-local-pinned-image must have the failurePolicy Fail"], admission_policy.problems("local", manifests))

    def test_a_policy_without_a_message_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.POLICY, "jaypay-local-pinned-image")["spec"]["validations"] = [{"expression": "true"}]

        self.assertEqual(["the policy jaypay-local-pinned-image needs an expression and a message in every validation"],
                         admission_policy.problems("local", manifests))

    def test_a_project_that_may_not_create_the_policies_is_a_problem(self):
        manifests = environment("local")
        find(manifests, "AppProject", "local")["spec"]["clusterResourceWhitelist"] = []

        self.assertEqual(["the AppProject local must allow exactly the ValidatingAdmissionPolicies and their bindings named jaypay-local-*"],
                         admission_policy.problems("local", manifests))

    def test_a_project_that_may_create_any_cluster_resource_is_a_problem(self):
        manifests = environment("local")
        find(manifests, "AppProject", "local")["spec"]["clusterResourceWhitelist"] = [{"group": "*", "kind": "*"}]

        self.assertEqual(["the AppProject local must allow exactly the ValidatingAdmissionPolicies and their bindings named jaypay-local-*"],
                         admission_policy.problems("local", manifests))

    def test_the_actions_of_each_rule_are_read_from_the_bindings(self):
        self.assertEqual({rule: ["Deny", "Audit"] for rule in admission_policy.RULES},
                         admission_policy.actions("local", environment("local", ("Deny", "Audit"))))


class TypeCheckTest(unittest.TestCase):
    def test_bindings_that_take_the_wanted_action_have_no_problem(self):
        self.assertEqual([], admission_policy.action_problems("local", environment("local"), "Warn"))
        self.assertEqual([], admission_policy.action_problems("dev", environment("dev", ("Deny", "Audit")), "Deny"))

    def test_a_binding_that_refuses_where_it_should_warn_is_a_problem(self):
        manifests = environment("local")
        find(manifests, admission_policy.BINDING, "jaypay-local-memory-limit")["spec"]["validationActions"] = ["Deny", "Audit"]

        self.assertEqual(["the binding jaypay-local-memory-limit has the actions ['Deny', 'Audit'], not Warn"],
                         admission_policy.action_problems("local", manifests, "Warn"))

    def test_bindings_that_warn_where_they_should_refuse_are_a_problem(self):
        self.assertEqual([f"the binding jaypay-dev-{rule} has the actions ['Warn', 'Audit'], not Deny" for rule in admission_policy.RULES],
                         admission_policy.action_problems("dev", environment("dev"), "Deny"))

    def test_audit_alone_neither_warns_nor_refuses(self):
        self.assertEqual(3, len(admission_policy.action_problems("local", environment("local", ("Audit",)), "Warn")))

    def test_a_policy_the_api_server_checked_without_a_warning_has_no_problem(self):
        self.assertEqual([], admission_policy.type_check_problems({**policy("local", "non-root"), "status": {"typeChecking": {}}}))
        self.assertEqual([], admission_policy.type_check_problems(policy("local", "non-root")))

    def test_a_warning_of_the_type_check_is_a_problem(self):
        checked = {**policy("local", "non-root"), "status": {"typeChecking": {"expressionWarnings": [
            {"fieldRef": "spec.validations[0].expression", "warning": "undefined field 'image'"}]}}}

        self.assertEqual(["the API server found an error in spec.validations[0].expression of jaypay-local-non-root: undefined field 'image'"],
                         admission_policy.type_check_problems(checked))


class ProbePodsTest(unittest.TestCase):
    def test_the_conforming_pod_breaks_no_rule(self):
        self.assertEqual([], admission_policy.broken_rules(admission_policy.conforming_pod("local", IMAGE)["spec"]))

    def test_each_breaking_pod_breaks_its_rule_and_no_other(self):
        pods = admission_policy.breaking_pods("local", IMAGE)

        self.assertEqual(list(admission_policy.RULES), list(pods))
        for rule, pod in pods.items():
            self.assertEqual([rule], admission_policy.broken_rules(pod["spec"]))
            self.assertEqual("local", pod["metadata"]["namespace"])

    def test_an_init_container_by_tag_breaks_the_image_rule(self):
        pod = admission_policy.conforming_pod("local", IMAGE)["spec"]
        pod["initContainers"] = [{**pod["containers"][0], "image": "busybox:1.38.0-musl"}]

        self.assertEqual(["pinned-image"], admission_policy.broken_rules(pod))

    def test_an_ephemeral_container_needs_no_memory_limit(self):
        pod = admission_policy.conforming_pod("local", IMAGE)["spec"]
        pod["ephemeralContainers"] = [{key: value for key, value in pod["containers"][0].items() if key != "resources"}]

        self.assertEqual([], admission_policy.broken_rules(pod))

    def test_an_ephemeral_container_that_may_gain_privileges_breaks_the_rule(self):
        pod = admission_policy.conforming_pod("local", IMAGE)["spec"]
        pod["ephemeralContainers"] = [{"name": "guest", "image": IMAGE}]

        self.assertEqual(["non-root"], admission_policy.broken_rules(pod))

    def test_a_container_that_sets_the_user_root_breaks_the_rule_of_a_non_root_pod(self):
        pod = admission_policy.conforming_pod("local", IMAGE)["spec"]
        pod["containers"][0]["securityContext"]["runAsUser"] = 0

        self.assertEqual(["non-root"], admission_policy.broken_rules(pod))

    def test_an_image_under_an_unpinned_prefix_needs_no_digest(self):
        pod = admission_policy.conforming_pod("local", "localhost/jaypay-rs-banking-service:working-tree")["spec"]

        self.assertEqual(["pinned-image"], admission_policy.broken_rules(pod))
        self.assertEqual([], admission_policy.broken_rules(pod, unpinned=["localhost/jaypay-rs-"]))


class OutcomeTest(unittest.TestCase):
    WARNING = "Warning: Validation failed for ValidatingAdmissionPolicy 'jaypay-local-non-root' with binding 'jaypay-local-non-root': a rule\n"
    DENIAL = ("The pods \"probe\" is invalid: : ValidatingAdmissionPolicy 'jaypay-local-non-root' with binding 'jaypay-local-non-root' "
              "denied request: a rule\n")
    NAMES = [admission_policy.name("local", rule) for rule in admission_policy.RULES]

    def test_a_warning_that_names_the_policy_is_what_warn_expects(self):
        self.assertEqual([], admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Warn", "Audit"]}, "local", 0, self.WARNING))

    def test_no_warning_under_warn_is_a_problem(self):
        self.assertEqual(["the pod that breaks non-root got no warning of jaypay-local-non-root: pod/probe created (server dry run)"],
                         admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Warn", "Audit"]}, "local", 0, "pod/probe created (server dry run)"))

    def test_a_refusal_under_warn_is_a_problem(self):
        self.assertEqual([f"the pod that breaks non-root was refused, but its binding only warns: {self.DENIAL.strip()}"],
                         admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Warn", "Audit"]}, "local", 1, self.DENIAL))

    def test_a_refusal_that_names_the_policy_is_what_deny_expects(self):
        self.assertEqual([], admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Deny", "Audit"]}, "local", 1, self.DENIAL))

    def test_a_pod_that_passes_under_deny_is_a_problem(self):
        self.assertEqual([f"the pod that breaks non-root was not refused by jaypay-local-non-root: {self.WARNING.strip()}"],
                         admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Deny", "Audit"]}, "local", 0, self.WARNING))

    def test_a_warning_of_another_rule_is_a_problem(self):
        other = self.WARNING.replace("non-root", "memory-limit")

        self.assertEqual(["the pod that breaks non-root also set off jaypay-local-memory-limit: " + (self.WARNING + other).strip()],
                         admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Warn"]}, "local", 0, self.WARNING + other))

    def test_audit_alone_expects_the_pod_to_pass(self):
        self.assertEqual([], admission_policy.outcome_problems("non-root", self.NAMES, {"non-root": ["Audit"]}, "local", 0, ""))

    def test_the_conforming_pod_must_set_off_nothing(self):
        self.assertEqual([], admission_policy.outcome_problems(None, self.NAMES, {}, "local", 0, "pod/probe created (server dry run)"))
        self.assertEqual(["the pod that breaks no rule set off jaypay-local-non-root: " + self.WARNING.strip()],
                         admission_policy.outcome_problems(None, self.NAMES, {}, "local", 0, self.WARNING))

    def test_the_conforming_pod_that_fails_for_another_reason_is_a_problem(self):
        self.assertEqual(["the pod that breaks no rule was not accepted: error: no namespace"],
                         admission_policy.outcome_problems(None, self.NAMES, {}, "local", 1, "error: no namespace"))


if __name__ == "__main__":
    unittest.main()
