import unittest

from pull_request_labels import changes, labels_of


class LabelsOfTest(unittest.TestCase):
    def test_a_migration_of_a_service_is_a_schema(self):
        self.assertEqual(
            labels_of(["backend/services/money-service/migrations/0030_fees.sql"]), {"schema"})

    def test_a_source_file_named_like_a_migration_is_none(self):
        self.assertEqual(labels_of(["backend/services/money-service/src/migrations.rs"]), set())

    def test_the_contract_of_the_endpoints_and_a_schema_of_an_event_are_a_contract(self):
        self.assertEqual(labels_of(["docs/api-contract.md"]), {"contract"})
        self.assertEqual(labels_of(["docs/events/schemas/flow-step.v1.json"]), {"contract"})
        self.assertEqual(labels_of(["docs/events/asyncapi.json"]), {"contract"})

    def test_the_text_about_the_events_is_none(self):
        self.assertEqual(labels_of(["docs/events.md"]), set())

    def test_compose_a_chart_and_a_value_of_an_environment_are_a_workload(self):
        self.assertEqual(labels_of(["infra/docker/compose.yaml"]), {"workload"})
        self.assertEqual(labels_of(["deploy/charts/service/templates/deployment.yaml"]), {"workload"})
        self.assertEqual(labels_of(["deploy/envs/development/money-service.yaml"]), {"workload"})

    def test_the_text_about_the_deployment_is_none(self):
        self.assertEqual(labels_of(["deploy/README.md", "infra/docker/README.md"]), set())

    def test_a_check_and_a_workflow_are_the_gate(self):
        self.assertEqual(labels_of(["scripts/verify/verify.sh"]), {"gate"})
        self.assertEqual(labels_of([".github/workflows/ci.yml"]), {"gate"})

    def test_a_pull_request_gets_every_label_its_files_name(self):
        self.assertEqual(
            labels_of([
                "CHANGELOG.md",
                "backend/services/payment-service/migrations/0041_orders.sql",
                "docs/api-contract.md",
            ]),
            {"schema", "contract"})


class ChangesTest(unittest.TestCase):
    def test_a_missing_label_is_added_and_one_no_file_names_is_removed(self):
        self.assertEqual(
            changes(wanted={"schema"}, present={"gate", "bug", "release: 0.19.0"}),
            (["schema"], ["gate"]))

    def test_a_label_of_a_person_stays(self):
        self.assertEqual(changes(wanted=set(), present={"bug", "security"}), ([], []))

    def test_nothing_changes_when_the_labels_are_right(self):
        self.assertEqual(changes(wanted={"gate", "schema"}, present={"schema", "gate"}), ([], []))


if __name__ == "__main__":
    unittest.main()
