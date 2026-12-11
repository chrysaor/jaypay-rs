import unittest

import split_sarif


def finding(rule, *paths):
    return {
        "ruleId": rule,
        "locations": [{"physicalLocation": {"artifactLocation": {"uri": path}}} for path in paths],
    }


def report(*results):
    return {"version": "2.1.0", "runs": [{"tool": {"driver": {"name": "Trivy"}}, "results": list(results)}]}


def rules(part):
    return [result["ruleId"] for result in part["runs"][0]["results"]]


class Split(unittest.TestCase):
    def test_a_finding_goes_to_the_part_of_its_path_and_to_one_part_only(self):
        inside, outside = split_sarif.split(
            report(
                finding("A", "frontend/package-lock.json"),
                finding("B", "backend/Cargo.lock"),
                finding("C", "infra/docker/compose.yaml"),
                finding("D", "frontendish/file"),
            ),
            "frontend/",
        )
        self.assertEqual(rules(inside), ["A"])
        self.assertEqual(rules(outside), ["B", "C", "D"])

    def test_a_finding_without_a_location_stays_in_the_part_outside(self):
        inside, outside = split_sarif.split(report(finding("A")), "frontend/")
        self.assertEqual((rules(inside), rules(outside)), ([], ["A"]))

    def test_both_parts_keep_the_tool_and_the_version(self):
        inside, outside = split_sarif.split(report(), "frontend/")
        for part in (inside, outside):
            self.assertEqual(part["version"], "2.1.0")
            self.assertEqual(part["runs"][0]["tool"]["driver"]["name"], "Trivy")
            self.assertEqual(part["runs"][0]["results"], [])


if __name__ == "__main__":
    unittest.main()
