import json
import os
import shutil
import tempfile
import unittest

import events

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
KEPT = (events.FOLDER, events.PAGE, events.SHARED)


class EventsTest(unittest.TestCase):
    def repository(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for path in KEPT:
            source = os.path.join(ROOT, path)
            goal = os.path.join(folder.name, path)
            os.makedirs(os.path.dirname(goal), exist_ok=True)
            if os.path.isdir(source):
                shutil.copytree(source, goal)
            else:
                shutil.copy(source, goal)
        for service in os.listdir(os.path.join(ROOT, events.SERVICES)):
            source = os.path.join(ROOT, events.SERVICES, service, "src")
            if os.path.isdir(source):
                shutil.copytree(source, os.path.join(folder.name, events.SERVICES, service, "src"))
        return folder.name

    def document(self, root, change):
        path = os.path.join(root, events.DOCUMENT)
        with open(path, encoding="utf-8") as file:
            document = json.load(file)
        change(document)
        with open(path, "w", encoding="utf-8") as file:
            json.dump(document, file)

    def source(self, root, service, name, text):
        path = os.path.join(root, events.SERVICES, service, "src", name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)

    def test_the_repository_agrees_with_its_document(self):
        self.assertEqual(events.problems(ROOT), [])

    def test_a_copy_of_the_repository_agrees_too(self):
        self.assertEqual(events.problems(self.repository()), [])

    def test_a_topic_of_the_code_that_the_document_misses_is_a_problem(self):
        root = self.repository()
        self.source(root, "new-service", "lib.rs", 'pub const TOPIC: &str = "jaypay.new";\nProducer::new(a, TOPIC, b)\n')
        self.assertEqual(
            events.problems(root),
            [f"new-service writes jaypay.new and {events.DOCUMENT} does not say so"],
        )

    def test_a_service_that_starts_to_write_steps_without_the_document_is_a_problem(self):
        root = self.repository()
        self.source(root, "new-service", "lib.rs", "let flow = FlowEvents::start(&kafka, &metrics);\n")
        self.assertEqual(
            events.problems(root),
            [f"new-service writes jaypay.flow.events and {events.DOCUMENT} does not say so"],
        )

    def test_a_writer_the_document_names_and_the_code_does_not_have_is_a_problem(self):
        root = self.repository()
        self.document(
            root,
            lambda document: document["operations"].update(
                {"ghost": {"action": "send", "channel": {"$ref": "#/channels/flowEvents"}, "x-service": "ghost-service"}}
            ),
        )
        self.assertEqual(
            events.problems(root),
            [f"{events.DOCUMENT} says ghost-service writes jaypay.flow.events and the code does not"],
        )

    def test_a_schema_that_is_named_and_missing_and_one_that_nothing_names_are_problems(self):
        root = self.repository()
        folder = os.path.join(root, events.SCHEMAS)
        os.rename(os.path.join(folder, "flow-step.v1.json"), os.path.join(folder, "left.json"))
        self.assertEqual(
            events.problems(root),
            [
                f"{events.DOCUMENT} names the schema flow-step.v1.json and {events.SCHEMAS} has no such file",
                f"{events.SCHEMAS} has left.json and {events.DOCUMENT} does not name it",
            ],
        )

    def test_a_table_that_was_not_written_again_is_a_problem_and_writing_it_ends_that(self):
        root = self.repository()
        self.document(root, lambda document: document["channels"]["flowEvents"].update({"x-subject": "The flow"}))
        self.assertEqual(
            events.problems(root),
            [f"The events table of {events.PAGE} differs from {events.DOCUMENT}. Run make events"],
        )
        events.write(root)
        self.assertEqual(events.problems(root), [])

    def test_a_document_that_is_not_json_is_a_problem(self):
        root = self.repository()
        with open(os.path.join(root, events.DOCUMENT), "w", encoding="utf-8") as file:
            file.write("{")
        self.assertTrue(events.problems(root)[0].startswith(f"{events.DOCUMENT} cannot be read"))


if __name__ == "__main__":
    unittest.main()
