import json
import os
import subprocess
import sys
import unittest

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "terraform_descriptions.py")


def check(text):
    return subprocess.run([sys.executable, SCRIPT, "modules/example"], input=text, capture_output=True, text=True)


def document(inputs, outputs):
    return json.dumps(
        {
            "inputs": [{"name": name, "description": description} for name, description in inputs],
            "outputs": [{"name": name, "description": description} for name, description in outputs],
        }
    )


class TerraformDescriptionsTest(unittest.TestCase):
    def test_a_module_whose_variables_and_outputs_are_described_passes(self):
        result = check(document([("name", "The name.")], [("id", "The id.")]))

        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")

    def test_a_variable_without_a_description_is_named(self):
        result = check(document([("name", "The name."), ("zones", None)], []))

        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr, "modules/example: the variable zones has no description\n")

    def test_an_output_with_a_blank_description_is_named(self):
        result = check(document([], [("id", " ")]))

        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr, "modules/example: the output id has no description\n")

    def test_a_module_without_variables_passes(self):
        result = check(json.dumps({"inputs": None, "outputs": None}))

        self.assertEqual(result.returncode, 0)

    def test_output_that_is_not_json_fails(self):
        result = check("")

        self.assertEqual(result.returncode, 1)
        self.assertIn("terraform-docs wrote no JSON", result.stderr)


if __name__ == "__main__":
    unittest.main()
