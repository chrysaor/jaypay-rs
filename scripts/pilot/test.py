from pathlib import Path
import unittest


class Pilot(unittest.TestCase):
    workflow = Path(".github/workflows/smoke.yml").read_text()

    def test_dispatch(self):
        self.assertIn("expected_sha:", self.workflow)
        seed = self.workflow.split("  seed:\n")[1].split("    runs-on:")[0]
        for guard in ("github.event_name == 'workflow_dispatch'", "github.repository == 'chrysaor/jaypay-rs'",
                      "github.ref == 'refs/heads/feature/396-amd64-pilot'", "github.sha == inputs.expected_sha",
                      "github.run_attempt == 1"):
            self.assertIn(guard, seed)
        self.assertNotIn("||", seed)

    def test_no_publication(self):
        self.assertIn("contents: read", self.workflow)
        self.assertNotRegex(self.workflow, r": write|docker push|make push|--push|secrets\.|actions/cache@")

    def test_pair(self):
        pair = self.workflow.split("  pair:\n")[1].split("  compare:\n")[0]
        for step in ("needs: seed", "lane: [cold, warm]", "artifact-ids: ${{ needs.seed.outputs.artifact }}",
                     "github.run_attempt == 1", "scan-images", "./.github/actions/smoke", 'test "$LANE" = "$EXPECTED"'):
            self.assertIn(step, pair)
        self.assertLess(pair.index("scan-images"), pair.index("./.github/actions/smoke"))
        self.assertIn('test "$COLD" = "$WARM"', self.workflow)

    def test_fresh_runner(self):
        build = Path("scripts/pilot/build.sh").read_text()
        before_stubs = build.split("sh skeleton.sh")[0]
        self.assertRegex(before_stubs, r'mkdir -p "\$J(/stubs)?"')


if __name__ == "__main__":
    unittest.main()
