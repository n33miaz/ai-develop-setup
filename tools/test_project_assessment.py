"""Tests for tools/project_assessment.py."""

import builtins
import io
import json
import os
import subprocess
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

import project_assessment as subject
import routine
from routine_testkit import cp

PARAMS = subject.load_params()
NOW = datetime(2026, 1, 10, tzinfo=timezone.utc)
COMPLETE = {
    "Cargo.toml": "[package]\n",
    "src/lib.rs": "",
    "tests/lib_test.rs": "",
    "AGENTS.md": "rules " * 100,
    ".github/workflows/ci.yml": "jobs:\n  t:\n    steps:\n      - run: cargo test\n",
}


def fake_gh(conclusion="success", branch_prs=()):
    def run(args, token=None, cwd=None):
        if args[0] == "auth":
            return cp(stdout="token\n")
        if args[0] == "pr":
            return cp(stdout=json.dumps(list(branch_prs)))
        if "actions/runs" in args[1]:
            record = {"id": 1, "workflow": 1, "name": "CI", "event": "push", "conclusion": conclusion}
            return cp(stdout=json.dumps(record) + "\n")
        return cp()

    return run


class Folder(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.temp = Path(temporary.name).resolve()
        self.root = self.temp / "project"
        self.root.mkdir()

    def write(self, files, root=None):
        for name, text in files.items():
            path = (root or self.root) / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")

    def commit(self, message="one"):
        for args in (["add", "-A"], ["commit", "-q", "--allow-empty", "-m", message]):
            subprocess.run(["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@example.test",
                            "-c", "commit.gpgsign=false", *args], check=True, capture_output=True)

    def repository(self, files=COMPLETE):
        self.write(files)
        subprocess.run(["git", "init", "-q", "-b", "develop", str(self.root)], check=True, capture_output=True)
        self.commit()
        subprocess.run(["git", "-C", str(self.root), "update-ref", "refs/remotes/origin/develop", "HEAD"], check=True)

    def items(self, **kwargs):
        with mock.patch.object(routine, "run_gh", kwargs.pop("gh", fake_gh())):
            result = subject.run(self.root, PARAMS, **kwargs)
        return {item["id"]: item for item in result["items"]}, result


class AssessmentTest(Folder):
    def test_complete_project(self):
        self.repository()
        items, result = self.items(repo="owner/name")
        for key in ("test_command_discoverable", "ci_runs_tests", "base_branch_green", "agent_instructions", "test_files_per_source_file", "no_loose_work",
                    "no_large_source_files"):
            with self.subTest(key):
                self.assertEqual(items[key]["status"], "yes", items[key]["evidence"])
                self.assertTrue(items[key]["evidence"] and items[key]["consequence"])
        self.assertEqual(result["score"]["percent"], 100)
        self.assertIn("left out of the score: low redo rate", subject.render(result, PARAMS))

    def test_project_without_tests(self):
        self.write({"src/a.py": "", "README.md": "x"})
        items, _ = self.items()
        self.assertEqual((items["test_command_discoverable"]["status"], items["test_files_per_source_file"]["status"]), ("no", "no"))

    def test_test_files_without_a_command_are_partial(self):
        self.write({"src/a.js": "", "src/a.test.js": "", "package.json": '{"scripts": {}}'})
        self.assertEqual(self.items()[0]["test_command_discoverable"]["status"], "partial")

    def test_missing_and_silent_ci(self):
        self.write({"src/a.py": ""})
        self.assertEqual(self.items()[0]["ci_runs_tests"]["status"], "no")
        self.write({".github/workflows/ci.yml": "# cargo test\n- name: unit test\n  run: make build\n"})
        self.assertEqual(self.items()[0]["ci_runs_tests"]["status"], "partial")

    def test_unreadable_gh_is_unknown_not_no(self):
        self.repository()
        items, _ = self.items(repo="owner/name", gh=lambda *a, **k: cp(rc=1, stderr="offline"))
        for key in ("base_branch_green", "no_loose_work"):
            self.assertEqual(items[key]["status"], "unknown", items[key]["evidence"])

    def test_failed_base_is_no_and_running_base_is_partial(self):
        self.repository()
        for conclusion, expected in (("failure", "no"), (None, "partial")):
            items, _ = self.items(repo="owner/name", gh=fake_gh(conclusion))
            self.assertEqual(items["base_branch_green"]["status"], expected)

    def test_dirty_worktree_and_unmerged_branch_are_loose_work(self):
        self.repository()
        subprocess.run(["git", "-C", str(self.root), "checkout", "-q", "-b", "feature/x"], check=True)
        self.commit("two")
        self.write({"src/lib.rs": "changed"})
        item = self.items(repo="owner/name")[0]["no_loose_work"]
        self.assertEqual(item["status"], "partial")
        self.assertIn("1 unmerged branches without open PR (feature/x)", item["evidence"])
        opened = [{"state": "OPEN", "headRefName": "feature/x", "headRefOid": "0", "isCrossRepository": False}]
        item = self.items(repo="owner/name", gh=fake_gh(branch_prs=opened))[0]["no_loose_work"]
        self.assertIn("0 unmerged branches", item["evidence"])

    def test_configured_git_programs_do_not_run(self):
        self.repository({"a.txt": "one", ".gitattributes": "*.txt filter=x\n"})
        marker = (self.temp / "ran").as_posix()
        for key in ("filter.x.clean", "core.fsmonitor"):
            subprocess.run(["git", "-C", str(self.root), "config", key, f"echo >> '{marker}'; cat"], check=True)
        self.write({"a.txt": "two"})
        self.items(repo="owner/name")
        self.assertFalse(Path(marker).exists())


class ScoreTest(unittest.TestCase):
    def test_unknown_items_leave_the_denominator(self):
        items = [{"status": status, "weight": weight}
                 for status, weight in (("yes", 3), ("partial", 2), ("no", 1), ("unknown", 3))]
        self.assertEqual(subject.score(items, PARAMS), {"earned": 4, "applicable": 6, "percent": 67})
        self.assertIsNone(subject.score(items[3:], PARAMS)["percent"])


class RedoTest(Folder):
    def rate(self, names, project=None):
        lanes = self.temp / "lanes.jsonl"
        rows = [{"lane": name, "project": "one"} for name in names]
        rows += [{"event": "end", "lane": "a"}, {"lane": "review-a", "project": "one"}, {"lane": "a", "project": "one", "kind": "audit"}]
        lanes.write_text("".join(json.dumps(row) + "\n" for row in rows) + '{"cut', encoding="utf-8")
        return subject.check_redo_rate(str(lanes), project, PARAMS)

    def test_relaunches_are_counted_by_subject(self):
        self.assertEqual(self.rate(["a", "b", "c", "d", "e"])[0], "yes")
        status, evidence = self.rate(["a", "a-n2", "publish-a", "b", "c"])
        self.assertEqual(status, "no")
        self.assertIn("2 of 5", evidence)

    def test_too_few_launches_and_another_project_are_unknown(self):
        self.assertEqual(self.rate(["a", "b"])[0], "unknown")
        self.assertEqual(self.rate(["a"] * 6, project="two")[0], "unknown")


class SafetyTest(Folder):
    def link(self, link, target):
        try:
            if os.name == "nt" and target.is_dir():
                import _winapi

                _winapi.CreateJunction(str(target), str(link))
            else:
                os.symlink(target, link, target_is_directory=target.is_dir())
        except OSError as exc:
            self.skipTest(f"links are not available: {exc}")

    def opened(self):
        names = []
        real = io.open

        def record(file, *args, **kwargs):
            names.append(str(file).replace("\\", "/"))
            return real(file, *args, **kwargs)

        with mock.patch.object(builtins, "open", record), mock.patch.object(io, "open", record):
            self.items()
        return names

    def test_credential_and_secret_files_are_never_opened(self):
        # Every name matches a rule that reads file contents, were it not private.
        self.write({".env/Cargo.toml": "", ".claude-work/package.json": "", "secrets/pyproject.toml": "",
                    "test_token.py": "", "test_ok.py": "import unittest\n"})
        names = self.opened()
        self.assertTrue(any(name.endswith("test_ok.py") for name in names))
        self.assertFalse([name for name in names
                          if any(part in name for part in (".env", ".claude-work", "secrets", "test_token"))])
        for name in (".env.local", "auth.json", "id_rsa", "server.pem", "Credentials.txt"):
            self.assertTrue(subject.is_private(name, False, []), name)

    def test_links_leaving_the_folder_are_never_followed(self):
        outside = self.temp / "outside"
        self.write({"package.json": '{"scripts": {"test": "x"}}', "go.mod": ""}, root=outside)
        self.link(self.root / "linked", outside)
        self.assertEqual(subject.scan(self.root, PARAMS)[0], {})
        self.assertFalse([name for name in self.opened() if "linked" in name or "outside" in name])

    def test_incomplete_listing_is_unknown(self):
        self.write({"a.py": "", "b.py": ""})
        params = {**PARAMS, "graph": {**PARAMS["graph"], "max_entries": 1}}
        result = subject.run(self.root, params)
        self.assertEqual({item["status"] for item in result["items"]}, {"unknown"})


class ReuseTest(Folder):
    def assess(self, now=NOW, gh=None):
        return self.items(repo="owner/name", out=self.temp / "out", now=now, gh=gh or fake_gh())[1]

    def test_same_commit_reuses_until_it_expires(self):
        self.repository()
        first = self.assess()
        self.write({"AGENTS.md": "x"})
        again = self.assess(NOW + timedelta(days=6))
        self.assertEqual((again["reused"], again["items"]), (True, first["items"]))
        self.assertFalse(self.assess(NOW + timedelta(days=8))["reused"])

    def test_new_commit_recomputes(self):
        self.repository()
        first = self.assess()
        self.commit("two")
        self.assertTrue(self.assess()["reused"])  # a local commit does not move the base
        subprocess.run(["git", "-C", str(self.root), "update-ref", "refs/remotes/origin/develop", "HEAD"], check=True)
        second = self.assess()
        self.assertFalse(second["reused"])
        self.assertNotEqual(first["commit"], second["commit"])

    def test_unsettled_result_is_not_reused(self):
        self.repository()
        self.assess(gh=fake_gh(None))
        self.assertFalse(self.assess()["reused"])

    def test_nothing_is_written_without_out(self):
        self.repository()
        before = sorted(self.temp.rglob("*"))
        self.items(repo="owner/name")
        self.assertEqual(sorted(self.temp.rglob("*")), before)


if __name__ == "__main__":
    unittest.main()
