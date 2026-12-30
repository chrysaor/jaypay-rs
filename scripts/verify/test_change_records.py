import os
import tempfile
import unittest

import change_records

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")

WEB = """
pub fn router() -> Router {
    Router::new()
        .route("/things", get(list).post(add))
        .route(
            "/things/{id}",
            get(find::<S>).put(change::<S>).delete(remove::<S>),
        )
        .route("/things/{id}/changes", get(changes))
}
"""

TESTS = """
const RECORDED: &[(&str, &str)] = &[
    ("POST", "/things"),
    ("PUT", "/things/{id}"),
];
"""

TABLE = """
| Service | Route | Record | Where, or why it is exempt |
| --- | --- | --- | --- |
| thing-service | `POST /things` | Recorded | `thing_change` |
| thing-service | `PUT /things/{id}` | Recorded | `thing_change` |
| thing-service | `DELETE /things/{id}` | Exempt | Already recorded in `thing_removal` |
"""


class ChangeRecordsTest(unittest.TestCase):
    def repository(self, web=WEB, tests=TESTS, table=TABLE):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        service = os.path.join(folder.name, "backend", "services", "thing-service")
        os.makedirs(os.path.join(service, "src", "adapter"))
        os.makedirs(os.path.join(service, "tests"))
        os.makedirs(os.path.join(folder.name, "docs"))
        for path, text in [
            (os.path.join(service, "src", "adapter", "web.rs"), web),
            (os.path.join(service, "tests", "change_records.rs"), tests),
            (os.path.join(folder.name, "docs", "change-records.md"), table),
        ]:
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(text)
        return folder.name

    def test_every_route_that_changes_data_in_the_repository_is_recorded_or_exempt_with_a_reason(self):
        self.assertEqual(change_records.problems(ROOT), [])

    def test_the_check_sees_the_repository_routes(self):
        routes = change_records.changing_routes(ROOT)

        self.assertIn(("membership-service", "PUT", "/memberships/{id}"), routes)
        self.assertIn(("payment-service", "DELETE", "/merchants/{merchantId}/api-keys/{keyId}"), routes)
        self.assertNotIn(("membership-service", "GET", "/memberships/{id}"), routes)

    def test_a_route_in_a_module_under_web_is_seen(self):
        root = self.repository()
        module = os.path.join(root, "backend", "services", "thing-service", "src", "adapter", "web")
        os.makedirs(module)
        with open(os.path.join(module, "parts.rs"), "w", encoding="utf-8") as handle:
            handle.write('Router::new().route("/things/{id}/parts", post(add_part))')

        self.assertEqual(
            change_records.problems(root),
            ["thing-service POST /things/{id}/parts changes data and has no row in docs/change-records.md"],
        )

    def test_a_route_outside_the_web_modules_is_seen(self):
        root = self.repository()
        module = os.path.join(root, "backend", "services", "thing-service", "src", "adapter")
        os.makedirs(module, exist_ok=True)
        with open(os.path.join(module, "preparation.rs"), "w", encoding="utf-8") as handle:
            handle.write('Router::new().route("/things/{id}/cancel-requests", post(ask).get(asked))')

        self.assertEqual(
            change_records.problems(root),
            ["thing-service POST /things/{id}/cancel-requests changes data and has no row in docs/change-records.md"],
        )

    def test_a_route_written_over_several_lines_is_read_with_each_method(self):
        self.assertEqual(
            change_records.routes_of(WEB),
            [
                ("GET", "/things"),
                ("POST", "/things"),
                ("GET", "/things/{id}"),
                ("PUT", "/things/{id}"),
                ("DELETE", "/things/{id}"),
                ("GET", "/things/{id}/changes"),
            ],
        )

    def test_a_listed_repository_passes(self):
        self.assertEqual(change_records.problems(self.repository()), [])

    def test_a_new_route_that_changes_data_without_a_row_fails(self):
        web = WEB.replace('.route("/things/{id}/changes", get(changes))', '.route("/things/{id}/archive", post(archive))')

        found = change_records.problems(self.repository(web=web))

        self.assertEqual(found, [f"thing-service POST /things/{{id}}/archive changes data and has no row in {change_records.DOCUMENT}"])

    def test_a_row_whose_route_is_gone_fails(self):
        found = change_records.problems(self.repository(table=TABLE + "| thing-service | `POST /gone` | Exempt | Reads a thing only |\n"))

        self.assertEqual(found, [f"thing-service POST /gone has a row in {change_records.DOCUMENT} but no route"])

    def test_an_exempt_route_without_a_reason_fails(self):
        table = TABLE.replace("Already recorded in `thing_removal`", "")

        self.assertEqual(change_records.problems(self.repository(table=table)), ["thing-service DELETE /things/{id} is Exempt without a reason"])

    def test_a_recorded_route_that_its_test_does_not_send_fails(self):
        tests = TESTS.replace('    ("PUT", "/things/{id}"),\n', "")

        self.assertEqual(
            change_records.problems(self.repository(tests=tests)),
            ["thing-service PUT /things/{id} is Recorded but missing from RECORDED in its tests/change_records.rs"],
        )

    def test_a_row_that_is_neither_recorded_nor_exempt_fails(self):
        table = TABLE.replace("| Exempt |", "| Later |")

        self.assertEqual(change_records.problems(self.repository(table=table)), ["thing-service DELETE /things/{id} is neither Recorded nor Exempt"])


if __name__ == "__main__":
    unittest.main()
