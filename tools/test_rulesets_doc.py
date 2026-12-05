"""The documented ruleset pins ci-ok to the GitHub Actions app, and only the expected workflows publish ci-ok."""

import json
import re
import tempfile
import unittest
from pathlib import Path

from check_deps import ROOT

GITHUB_ACTIONS_APP_ID = 15368
WORKFLOWS = ROOT / ".github" / "workflows"


def documented_ruleset():
    text = (ROOT / "docs" / "rulesets.md").read_text(encoding="utf-8")
    for block in re.findall(r"```json\n(.*?)\n```", text, re.S):
        data = json.loads(block)
        if data.get("name") == "protected-branches-base":
            return data
    raise AssertionError("ruleset JSON not found in docs/rulesets.md")


def ci_ok_publishers(workflows_dir=WORKFLOWS):
    found = set()
    for path in sorted(workflows_dir.glob("*.y*ml")):
        for line in path.read_text(encoding="utf-8").splitlines():
            if re.fullmatch(r"\s+(name:\s*)?['\"]?ci-ok['\"]?:?\s*(#.*)?", line):
                found.add((path.name, "job"))
            if re.search(r"\b(context|name)=['\"]?ci-ok\b", line):
                found.add((path.name, "api"))
    return found


class RulesetDocTest(unittest.TestCase):
    def test_ci_ok_is_pinned_to_github_actions(self):
        rules = {rule["type"]: rule for rule in documented_ruleset()["rules"]}
        checks = rules["required_status_checks"]["parameters"]["required_status_checks"]
        self.assertEqual(checks, [{"context": "ci-ok", "integration_id": GITHUB_ACTIONS_APP_ID}])

    def test_only_expected_workflows_publish_ci_ok(self):
        self.assertEqual(
            ci_ok_publishers(),
            {("ci.yml", "job"), ("dependabot-coauthor.yml", "api")},
        )

    def test_ci_ok_job_name_matches_trailing_yaml_comment(self):
        with tempfile.TemporaryDirectory() as tmp:
            workflows = Path(tmp)
            (workflows / "commented.yml").write_text(
                "jobs:\n  gate:\n    name: ci-ok # required gate\n",
                encoding="utf-8",
            )
            self.assertEqual(ci_ok_publishers(workflows), {("commented.yml", "job")})


if __name__ == "__main__":
    unittest.main()
