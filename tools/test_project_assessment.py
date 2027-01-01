"""Tests for tools/project_assessment.py."""

import builtins
import contextlib
import hashlib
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
LIVE = ("base_branch_green", "no_loose_work")
COMPLETE = {
    "Cargo.toml": "[package]\n",
    "src/lib.rs": "",
    "tests/lib_test.rs": "",
    "AGENTS.md": "rules " * 100,
    ".github/workflows/ci.yml": "on: pull_request\njobs:\n  t:\n    steps:\n      - run: cargo test\n",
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
        item = self.items(repo="owner/name")[0]["no_loose_work"]
        self.assertFalse(Path(marker).exists())
        self.assertIn("1 dirty or unpushed worktrees", item["evidence"])

    def test_unreadable_manifest_and_workflow_are_unknown(self):
        self.write({"src/a.js": "", "package.json": '{"scripts": {"test": "x"}}',
                    ".github/workflows/ci.yml": "run: npm test\n"})
        real = builtins.open

        def deny(file, *args, **kwargs):
            if str(file).endswith(("package.json", "ci.yml")):
                raise PermissionError("denied")
            return real(file, *args, **kwargs)

        with mock.patch.object(builtins, "open", deny):
            items, result = self.items()
        for key in ("test_command_discoverable", "ci_runs_tests"):
            self.assertEqual(items[key]["status"], "unknown", items[key]["evidence"])
        self.assertTrue(result["transient"])

    def test_empty_instruction_file_is_partial(self):
        self.write({"AGENTS.md": ""})
        item = self.items()[0]["agent_instructions"]
        self.assertEqual((item["status"], item["evidence"]), ("partial", "AGENTS.md (0 bytes)"))

    def test_failed_base_with_a_pending_check_is_transient(self):
        self.repository()
        plain = fake_gh("failure")

        def gh(args, token=None, cwd=None):
            if args[0] == "api" and "/status?" in args[1]:
                return cp(stdout=json.dumps({"context": "slow", "state": "pending"}) + "\n")
            return plain(args, token, cwd)

        items, result = self.items(repo="owner/name", gh=gh)
        self.assertEqual((items["base_branch_green"]["status"], result["transient"]), ("no", True))

    def test_saturated_pull_requests_do_not_prove_an_orphan_branch(self):
        self.repository()
        subprocess.run(["git", "-C", str(self.root), "checkout", "-q", "-b", "feature/x"], check=True)
        self.commit("two")
        sample = [{"state": "CLOSED", "headRefName": "old", "headRefOid": "0", "isCrossRepository": False}]
        with mock.patch.dict(PARAMS["limits"], {"pull_requests": 1}):
            item = self.items(repo="owner/name", gh=fake_gh(branch_prs=sample))[0]["no_loose_work"]
        self.assertEqual(item["status"], "unknown", item["evidence"])

    def test_missing_base_object_is_not_fetched(self):
        self.repository()
        marker = self.temp / "ran"
        for key, value in (("core.repositoryformatversion", "1"), ("extensions.partialClone", "p"),
                           ("remote.p.url", self.root.as_posix()), ("remote.p.promisor", "true"),
                           ("remote.p.uploadpack", f"echo >> '{marker.as_posix()}'; false")):
            subprocess.run(["git", "-C", str(self.root), "config", key, value], check=True)
        (self.root / ".git/refs/remotes/origin/develop").write_text("1" * 40 + "\n", encoding="ascii")
        self.items(repo="owner/name")
        self.assertFalse(marker.exists())

    def test_filters_of_a_linked_worktree_do_not_run(self):
        self.repository({"a.txt": "one", ".gitattributes": "*.txt filter=x\n"})
        linked, marker = self.temp / "linked", self.temp / "ran"
        for root, args in ((self.root, ["config", "extensions.worktreeConfig", "true"]),
                           (self.root, ["worktree", "add", "-q", "-b", "feature/x", str(linked)]),
                           (linked, ["config", "--worktree", "filter.x.clean",
                                     f"echo >> '{marker.as_posix()}'; cat"])):
            subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True)
        (linked / "a.txt").write_text("two", encoding="utf-8")
        item = self.items(repo="owner/name")[0]["no_loose_work"]
        self.assertFalse(marker.exists())
        self.assertIn("1 dirty or unpushed worktrees (linked)", item["evidence"])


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

    def unlink_folder(self, link):
        # A junction is removed as a folder, a symbolic link as a file.
        (os.rmdir if os.name == "nt" else os.unlink)(link)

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

    def test_file_swapped_after_the_listing_is_not_read(self):
        outside = self.temp / "outside"
        self.write({"package.json": '{"scripts": {"test": "x"}}'}, root=outside)
        self.write({"sub/package.json": "{}"})
        files = subject.scan(self.root, PARAMS)[0]
        (self.root / "sub").rename(self.temp / "moved")
        self.link(self.root / "sub", outside)
        status, evidence = subject.check_test_command(self.root, files, PARAMS)[:2]
        self.assertEqual(status, "unknown", evidence)

    def test_lanes_file_in_a_login_folder_is_not_touched(self):
        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        self.write({".codex/records.jsonl": rows}, root=self.temp)
        self.link(self.temp / "alias", self.temp / ".codex")
        for folder in (".codex", "alias"):
            with self.subTest(folder):
                lanes = str(self.temp / folder / "records.jsonl")
                before = subject.input_key(None, lanes, None, PARAMS)
                self.assertEqual(subject.check_redo_rate(lanes, None, PARAMS)[0], "unknown")
                with open(lanes, "a", encoding="utf-8") as handle:
                    handle.write(rows)
                self.assertEqual(subject.input_key(None, lanes, None, PARAMS), before)

    def test_incomplete_listing_is_unknown(self):
        self.write({"a.py": "", "b.py": ""})
        params = {**PARAMS, "graph": {**PARAMS["graph"], "max_entries": 1}}
        result = subject.run(self.root, params)
        self.assertEqual({item["status"] for item in result["items"]}, {"unknown"})


class ReuseTest(Folder):
    def assess(self, now=NOW, gh=None):
        return self.items(repo="owner/name", out=self.temp / "out", now=now, gh=gh or fake_gh())[1]

    def settled(self, result):
        return [item for item in result["items"] if item["id"] not in LIVE]

    def item(self, result, key):
        return next(item for item in result["items"] if item["id"] == key)

    def test_same_commit_reuses_until_it_expires(self):
        self.repository()
        first = self.assess()
        self.write({"AGENTS.md": "x"})
        again = self.assess(NOW + timedelta(days=6))
        self.assertEqual((again["reused"], self.settled(again)), (True, self.settled(first)))
        self.assertFalse(self.assess(NOW + timedelta(days=8))["reused"])

    def test_new_loose_work_shows_in_a_stored_result(self):
        self.repository()
        first = self.assess()
        self.assertEqual((self.item(first, "no_loose_work")["status"], first["score"]["percent"]), ("yes", 100))
        self.write({"src/lib.rs": "changed"})
        dirty = self.assess()
        self.assertEqual((dirty["reused"], self.item(dirty, "no_loose_work")["status"]), (True, "partial"))
        self.assertLess(dirty["score"]["percent"], 100)
        self.assertEqual(dirty["score"], subject.score(dirty["items"], PARAMS))

    def test_new_unmerged_branch_shows_in_a_stored_result(self):
        self.repository()
        first = self.assess()
        subprocess.run(["git", "-C", str(self.root), "checkout", "-q", "-b", "feature/x"], check=True)
        self.commit("two")
        again = self.assess()
        self.assertTrue(again["reused"])
        self.assertIn("(feature/x)", self.item(again, "no_loose_work")["evidence"])
        self.assertLess(again["score"]["percent"], first["score"]["percent"])

    def test_rerun_of_the_same_commit_shows_in_a_stored_result(self):
        self.repository()
        first = self.assess(gh=fake_gh("failure"))
        again = self.assess()
        self.assertEqual([self.item(result, "base_branch_green")["status"] for result in (first, again)],
                         ["no", "yes"])
        self.assertTrue(again["reused"])
        self.assertGreater(again["score"]["percent"], first["score"]["percent"])
        self.assertIn("(stored result; read now: base branch green, no loose work)", subject.render(again, PARAMS))

    def test_unreadable_live_items_are_unknown_in_a_stored_result(self):
        self.repository()
        first = self.assess()
        offline = self.assess(gh=lambda *a, **k: cp(rc=1, stderr="offline"))
        self.assertEqual((offline["reused"], offline["transient"]), (True, True))
        self.assertEqual({self.item(offline, key)["status"] for key in LIVE}, {"unknown"})
        self.assertEqual(self.settled(offline), self.settled(first))
        again = self.assess()
        self.assertEqual((again["reused"], again["items"]), (True, first["items"]))

    def test_reading_live_items_does_not_extend_the_stored_age(self):
        self.repository()
        first = self.assess(gh=fake_gh("failure"))
        again = self.assess(NOW + timedelta(days=6))
        self.assertEqual(self.item(again, "base_branch_green")["status"], "yes")
        self.assertEqual((again["reused"], again["assessed_at"]), (True, first["assessed_at"]))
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

    def test_existing_temporary_name_is_not_overwritten(self):
        self.repository()
        out = self.temp / "out"
        digest = hashlib.sha256(str(self.root).encode()).hexdigest()[:8]
        self.write({f"project-{digest}.tmp": "keep"}, root=out)
        self.assess()
        self.assertEqual((out / f"project-{digest}.tmp").read_text(encoding="utf-8"), "keep")
        self.assertEqual(sorted(path.suffix for path in out.iterdir()), [".json", ".tmp"])


class AuditTest(Folder):
    link, unlink_folder = SafetyTest.link, SafetyTest.unlink_folder

    def git(self, *args):
        subprocess.run(["git", "-C", str(self.root), *args], check=True, capture_output=True)

    def test_folder_swapped_for_a_link_during_the_listing_is_dropped(self):
        outside = self.temp / "outside"
        self.write({"package.json": "{}"}, root=outside)
        self.write({"sub/go.mod": ""})
        real = os.scandir

        def swap(folder):
            if Path(folder) == self.root / "sub":
                (self.root / "sub").rename(self.temp / "moved")
                self.link(self.root / "sub", outside)
            return real(folder)

        with mock.patch.object(os, "scandir", swap):
            files, complete = subject.scan(self.root, PARAMS)
        self.assertEqual((dict(files), complete), ({}, False))

    def test_lanes_folder_swapped_before_the_open_is_not_read(self):
        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        self.write({"records.jsonl": rows}, root=self.temp / "outside")
        self.write({"data/records.jsonl": rows})
        lanes, real = self.root / "data" / "records.jsonl", io.open

        def swap(file, *args, **kwargs):
            if str(file) == str(lanes) and not (self.temp / "moved").exists():
                (self.root / "data").rename(self.temp / "moved")
                self.link(self.root / "data", self.temp / "outside")
            return real(file, *args, **kwargs)

        with mock.patch.object(builtins, "open", swap), mock.patch.object(io, "open", swap):
            status = subject.check_redo_rate(str(lanes), None, PARAMS)[0]
        self.assertEqual(status, "unknown")

    def test_report_behind_a_link_is_neither_read_nor_replaced(self):
        self.repository()
        real = self.temp / "real"
        self.items(repo="owner/name", out=real / "sub", now=NOW)
        report = next((real / "sub").iterdir())
        before = report.read_bytes()
        self.link(self.temp / "alias", real)
        self.link(self.temp / "direct", real / "sub")
        for out in (self.temp / "direct", self.temp / "alias" / "sub", self.temp / "alias" / "new"):
            with self.subTest(out.name), self.assertRaisesRegex(RuntimeError, "goes through a link"):
                self.items(repo="owner/name", out=out, now=NOW + timedelta(days=1))
            self.assertEqual(report.read_bytes(), before)
        self.assertEqual(sorted(real.rglob("*")), [real / "sub", report])

    def test_output_folder_swapped_before_the_write_replaces_nothing(self):
        self.repository()
        out, outside, moved = self.temp / "out", self.temp / "outside", self.temp / "moved"
        self.items(repo="owner/name", out=out, now=NOW)
        name = next(out.iterdir()).name
        self.write({name: "keep"}, root=outside)
        make, unlink = tempfile.mkstemp, os.unlink
        for swapped_back in (False, True):
            written = []
            if moved.exists():  # the previous case left the link in place
                self.unlink_folder(out)
                moved.rename(out)

            def swap(*args, **kwargs):
                out.rename(moved)
                self.link(out, outside)
                made = make(*args, **kwargs)
                if swapped_back:
                    self.unlink_folder(out)
                    moved.rename(out)
                return made

            def record(path, *args, **kwargs):
                if str(path).endswith(".part") and os.path.exists(path):
                    written.append(Path(path).read_bytes())
                unlink(path, *args, **kwargs)

            with self.subTest(swapped_back=swapped_back):
                with (mock.patch.object(tempfile, "mkstemp", swap), mock.patch.object(os, "unlink", record),
                        self.assertRaisesRegex(RuntimeError, "goes through a link")):
                    self.items(repo="owner/name", out=out, now=NOW + timedelta(days=30))
                self.assertEqual(written, [] if swapped_back else [b""])
                self.assertEqual((outside / name).read_text(encoding="utf-8"), "keep")
                if not swapped_back:
                    self.assertEqual([path.name for path in outside.iterdir()], [name])

    def test_file_reached_through_a_swapped_folder_is_not_read(self):
        outside = self.temp / "outside"
        self.write({"runs.jsonl": "outside"}, root=outside)
        self.assertEqual(subject.read_unlinked(outside / "runs.jsonl"), "outside")
        self.link(self.temp / "alias", outside)
        with self.assertRaises(OSError):
            subject.read_unlinked(self.temp / "alias" / "runs.jsonl")

    @unittest.skipUnless(os.name == "nt", "network share paths are a Windows form")
    def test_lanes_file_on_a_private_share_is_not_opened(self):
        params = {**PARAMS, "graph": {**PARAMS["graph"], "extra_secret_markers": ["payroll"]}}
        for lanes in (r"\\host\payroll-2026\runs.jsonl", r"\\?\UNC\host\secret-share\runs.jsonl"):
            with (self.subTest(lanes), mock.patch.object(subject, "through_link", return_value=False),
                    mock.patch.object(subject, "in_login_folder", return_value=False),
                    mock.patch.object(subject, "read_unlinked", side_effect=AssertionError("opened"))):
                self.assertEqual(subject.check_redo_rate(lanes, None, params)[0], "unknown")

    @unittest.skipUnless(os.name == "nt", "short names are a Windows form")
    def test_lanes_file_under_the_short_form_of_a_private_name_is_not_opened(self):
        import ctypes

        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        params = {**PARAMS, "graph": {**PARAMS["graph"], "extra_secret_markers": ["payroll"]}}
        folders = ("payroll-2026", ".ssh", "credentials-store", "password-store", "ordinary-folder")
        self.write({f"{folder}/runs.jsonl": rows for folder in folders})
        unset = subject.input_key(None, None, None, params)
        for folder in folders:
            buffer = ctypes.create_unicode_buffer(32768)
            ctypes.windll.kernel32.GetShortPathNameW(str(self.root / folder), buffer, len(buffer))
            short = Path(buffer.value).name
            if short.lower() in ("", folder):
                self.skipTest("this volume has no short names")
            lanes = str(self.root / short / "runs.jsonl")
            with self.subTest(short):
                if folder == "ordinary-folder":
                    self.assertEqual(subject.check_redo_rate(lanes, None, params)[0], "yes")
                    continue
                with mock.patch.object(subject, "read_unlinked", side_effect=AssertionError("opened")):
                    self.assertEqual(subject.check_redo_rate(lanes, None, params)[0], "unknown")
                self.assertEqual(subject.input_key(None, lanes, None, params), unset)

    @unittest.skipUnless(os.name == "nt", "drive letters are a Windows form")
    def test_lanes_file_on_a_drive_that_stands_for_a_private_folder_is_not_opened(self):
        real = os.path.realpath
        for target in ("\\\\host\\secret-share\\", "C:\\secret-archive"):
            def resolve(path, *args, target=target, **kwargs):
                return target if str(path) == "Z:\\" else real(path, *args, **kwargs)

            with (self.subTest(target), mock.patch.object(os.path, "realpath", resolve),
                    mock.patch.object(subject, "through_link", return_value=False),
                    mock.patch.object(subject, "in_login_folder", return_value=False),
                    mock.patch.object(subject, "read_unlinked", side_effect=AssertionError("opened"))):
                self.assertEqual(subject.check_redo_rate("Z:\\runs.jsonl", None, PARAMS)[0], "unknown")

    @unittest.skipIf(os.name == "nt", 'Windows applies ".." before it follows a link')
    def test_parent_of_a_link_is_not_collapsed(self):
        self.repository()
        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        self.write({"runs.jsonl": rows, "out/keep": "", "plain/keep": ""}, root=self.temp)
        self.write({"deep/keep": ""}, root=self.temp / "outside")
        self.link(self.temp / "alias", self.temp / "outside" / "deep")
        self.assertEqual(subject.check_redo_rate(f"{self.temp}/plain/../runs.jsonl", None, PARAMS)[0], "yes")
        with mock.patch.object(subject, "read_unlinked", side_effect=AssertionError("opened")):
            self.assertEqual(subject.check_redo_rate(f"{self.temp}/alias/../runs.jsonl", None, PARAMS)[0], "unknown")
        with self.assertRaisesRegex(RuntimeError, "goes through a link"):
            self.items(repo="owner/name", out=Path(f"{self.temp}/alias/../out"), now=NOW)
        self.assertEqual([path.name for path in (self.temp / "out").iterdir()], ["keep"])

    def test_lanes_file_under_a_private_name_is_not_opened(self):
        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        params = {**PARAMS, "graph": {**PARAMS["graph"], "extra_secret_markers": ["payroll"]}}
        names = ("secret-archive/runs.jsonl", "secret-archive/sub/runs.jsonl", "payroll-2026/runs.jsonl", "data/payroll.jsonl")
        self.write(dict.fromkeys((*names, "data/runs.jsonl"), rows))
        self.assertEqual(subject.check_redo_rate(str(self.root / "data/runs.jsonl"), None, params)[0], "yes")
        unset = subject.input_key(None, None, None, params)
        for name in names:
            with self.subTest(name), mock.patch.object(subject, "read_unlinked", side_effect=AssertionError("opened")):
                lanes = str(self.root / name)
                self.assertEqual(subject.check_redo_rate(lanes, None, params)[0], "unknown")
                self.assertEqual(subject.input_key(None, lanes, None, params), unset)

    def test_folder_with_a_login_file_is_left_out(self):
        rows = "".join(json.dumps({"lane": name}) + "\n" for name in "abcde")
        self.write({"profile/auth.json": "", "profile/package.json": "{}", "profile/sub/go.mod": "",
                    "profile/logs/records.jsonl": rows, "ok.py": ""})
        self.assertEqual(list(subject.scan(self.root, PARAMS)[0]), ["ok.py"])
        lanes = str(self.root / "profile" / "logs" / "records.jsonl")
        self.assertEqual(subject.check_redo_rate(lanes, None, PARAMS)[0], "unknown")
        for root in (self.root / "profile", self.root / "profile" / "sub"):
            with self.subTest(root.name), self.assertRaises(RuntimeError):
                subject.run(root, PARAMS)

    def test_git_status_leaves_private_tracked_files_alone(self):
        names = (".env", "secrets/a.txt", "server.pem", "profile/auth.json", "profile/settings.txt", ".codex-x/a.txt")
        self.repository({**COMPLETE, **{name: "one" for name in names}})
        self.write({name: "changed" for name in names})
        real, seen = routine.run_git, []

        def record(path, args):
            result = real(path, args)
            if args[0] == "status":
                seen.append(result.stdout)
            return result

        with mock.patch.object(routine, "run_git", record):
            item = self.items(repo="owner/name")[0]["no_loose_work"]
        self.assertEqual((seen, item["status"]), ([""], "yes"), item["evidence"])

    def test_inherited_git_filters_do_not_run(self):
        self.repository({"a.txt": "one", ".gitattributes": "*.txt filter=x\n"})
        marker, config = self.temp / "ran", self.temp / "global.gitconfig"
        config.write_text("", encoding="utf-8")
        subprocess.run(["git", "config", "--file", str(config), "filter.x.clean",
                        f"echo >> '{marker.as_posix()}'; cat"], check=True)
        self.write({"a.txt": "two"})
        with mock.patch.dict(os.environ, {"GIT_CONFIG_GLOBAL": str(config)}):
            self.items(repo="owner/name")
        self.assertFalse(marker.exists())

    def test_submodule_that_asks_to_be_read_is_not_entered(self):
        self.repository()
        sub, marker = self.root / "sub", self.temp / "ran"
        self.write({"b.txt": "one", ".gitattributes": "*.txt filter=x\n"}, sub)
        for args in (["init", "-q"], ["add", "-A"],
                     ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false",
                      "commit", "-q", "-m", "one"],
                     ["config", "filter.x.clean", f"echo >> '{marker.as_posix()}'; cat"]):
            subprocess.run(["git", "-C", str(sub), *args], check=True, capture_output=True)
        self.write({".gitmodules": '[submodule "sub"]\n\tpath = sub\n\turl = ./sub\n\tignore = none\n'})
        self.commit("two")
        self.write({"b.txt": "two"}, sub)
        self.items(repo="owner/name")
        self.assertFalse(marker.exists())

    def test_filter_with_an_undecodable_name_is_refused(self):
        self.repository({"a.txt": "one"})
        marker = self.temp / "ran"
        (self.root / ".gitattributes").write_bytes(b"a.txt filter=\xff\n")
        with open(self.root / ".git" / "config", "ab") as config:
            config.write(b'[filter "\xff"]\n\tclean = "echo >> \'' + os.fsencode(marker.as_posix()) + b'\'; cat"\n')
        self.write({"a.txt": "two"})
        with self.assertRaisesRegex(RuntimeError, "UTF-8"):
            self.items(repo="owner/name")
        self.assertFalse(marker.exists())

    def test_profile_folder_with_an_undecodable_name_stops_git_status(self):
        with mock.patch.object(routine, "run_git", return_value=cp(stdout="\ufffd/auth.json\0")), \
                self.assertRaisesRegex(RuntimeError, "UTF-8"):
            subject.private_pathspecs(self.root, PARAMS)

    def test_stored_live_flag_does_not_choose_what_is_read_again(self):
        self.repository()
        out = self.temp / "out"
        self.items(repo="owner/name", out=out, now=NOW)
        stored_at = next(out.glob("*.json"))
        original = stored_at.read_text(encoding="utf-8")
        for change in ("false", "missing"):
            with self.subTest(change):
                stored = json.loads(original)
                item = next(item for item in stored["items"] if item["id"] == "base_branch_green")
                if change == "false":
                    item["live"] = False
                else:
                    del item["live"]
                stored_at.write_text(json.dumps(stored), encoding="utf-8")
                items = self.items(repo="owner/name", out=out, now=NOW, gh=fake_gh("failure"))[0]
                self.assertEqual(items["base_branch_green"]["status"], "no")

    def test_dependency_named_test_is_not_a_test_script(self):
        self.write({"package.json": '{"dependencies": {"test": "1.0.0"}}'})
        self.assertEqual(self.items()[0]["test_command_discoverable"]["status"], "no")

    def test_ci_needs_a_test_step_on_pull_requests(self):
        job = "jobs:\n  t:\n    steps:\n      - run: {}\n"
        for on, command, expected in (
                ("workflow_dispatch", "npm install jest", "partial"),
                ("workflow_dispatch", "npm test", "partial"),
                ("pull_request", "npm install jest", "partial"),
                ("pull_request", "pip install pytest && pytest", "yes"),
                ("[push]", "npm test", "yes"),
                ("\n  push:\n    branches: [main]", "npm test", "partial")):
            with self.subTest(on=on, command=command):
                self.write({".github/workflows/ci.yml": f"on: {on}\n" + job.format(command)})
                self.assertEqual(self.items()[0]["ci_runs_tests"]["status"], expected)
        self.write({".github/workflows/ci.yml": "on:\n  pull_request:\njobs:\n  t:\n"
                                                "    uses: ./.github/workflows/t.yml\n",
                    ".github/workflows/t.yml": "on: workflow_call\n" + job.format("npm test")})
        self.assertEqual(self.items()[0]["ci_runs_tests"]["status"], "yes")

    def test_ci_metadata_naming_a_test_tool_is_not_a_test_run(self):
        head = "on: pull_request\njobs:\n  t:\n    env:\n      REPORT_FORMAT: jest\n    steps:\n"
        for name, body in (
                (".github/workflows/ci.yml", head + "      - run: echo ready\n"),
                (".github/workflows/ci.yml", head + "      - uses: owner/jest-report@v1\n        with:\n"
                                                    "          tool: pytest\n      - run: echo ready # jest\n"),
                (".github/workflows/ci.yml", head + "      - run: |\n          echo ready\n        env:\n"
                                                    "          TOOL: pytest\n"),
                (".gitlab-ci.yml", "variables:\n  TOOL: jest\nt:\n  script:\n    - echo ready\n"),
                ("azure-pipelines.yml", "variables:\n  tool: jest\nsteps:\n  - script: echo ready\n"
                                        "    displayName: jest report\n"),
                (".circleci/config.yml", "jobs:\n  t:\n    steps:\n      - run:\n          name: jest report\n"
                                         "          command: echo ready\n"),
                ("Jenkinsfile", "environment { TOOL = 'jest' }\nstage('jest') { steps { sh 'echo ready' } }\n"
                                "// sh 'pytest'\n")):
            with self.subTest(name=name, body=body):
                self.write({name: body})
                item = self.items()[0]["ci_runs_tests"]
                self.assertEqual(item["status"], "partial", item["evidence"])
                (self.root / name).unlink()

    def test_ci_test_commands_are_found_in_each_format(self):
        head = "on: pull_request\njobs:\n  t:\n    steps:\n"
        for name, body, line in (
                (".github/workflows/ci.yml", head + "      - run: jest\n", 5),
                (".github/workflows/ci.yml", head + "      - name: t\n        run: |\n          echo\n\n"
                                                    "          pytest\n", 9),
                (".gitlab-ci.yml", "t:\n  script:\n  - echo\n  - jest\n", 4),
                (".gitlab-ci.yml", "t:\n  before_script: [pytest]\n", 2),
                ("azure-pipelines.yml", "steps:\n- bash: jest\n", 2),
                (".circleci/config.yml", "jobs:\n  t:\n    steps:\n      - run:\n          name: t\n"
                                         "          command: |\n            pytest\n", 7),
                ("Jenkinsfile", "steps {\n  sh(returnStdout: true, script: 'jest')\n}\n", 2),
                ("Jenkinsfile", "steps {\n  sh \'\'\'\n    echo\n    pytest\n  \'\'\'\n}\n", 4)):
            with self.subTest(name=name, body=body):
                self.write({name: body})
                item = self.items()[0]["ci_runs_tests"]
                self.assertEqual((item["status"], item["evidence"]), ("yes", f"{name}:{line}"))
                (self.root / name).unlink()

    def test_only_a_github_host_is_a_github_origin(self):
        self.repository()
        subprocess.run(["git", "-C", str(self.root), "remote", "add", "origin", "x"], check=True)
        for url, expected in (
                ("https://github.com/demo/widget.git", "demo/widget"),
                ("https://user@github.com/demo/widget", "demo/widget"),
                ("ssh://git@github.com:22/demo/widget.git", "demo/widget"),
                ("git@github.com:demo/widget.git", "demo/widget"),
                ("https://git.example.test/mirror/github.com/demo/widget.git", None),
                ("https://notgithub.com/demo/widget.git", None),
                ("git@git.example.test:github.com/demo/widget.git", None),
                ("https://github.com.example.test/demo/widget.git", None)):
            with self.subTest(url):
                subprocess.run(["git", "-C", str(self.root), "remote", "set-url", "origin", url], check=True)
                self.assertEqual(subject.origin_repo(self.root), expected)

    def test_only_a_successful_conclusion_makes_the_base_green(self):
        self.repository()
        for conclusion, expected in (("success", "yes"), ("neutral", "yes"), ("skipped", "yes"),
                                     ("stale", "unknown")):
            with self.subTest(conclusion):
                items, result = self.items(repo="owner/name", gh=fake_gh(conclusion))
                item = items["base_branch_green"]
                self.assertEqual((item["status"], result["transient"]), (expected, expected == "unknown"),
                                 item["evidence"])

    def test_lanes_read_failure_is_not_reused(self):
        self.repository()
        out, lanes, real = self.temp / "out", self.temp / "lanes.jsonl", io.open
        lanes.write_text("".join(json.dumps({"lane": name}) + "\n" for name in "abcde"), encoding="utf-8")

        def deny(file, *args, **kwargs):
            if str(file) == str(lanes):
                raise PermissionError("denied")
            return real(file, *args, **kwargs)

        with mock.patch.object(builtins, "open", deny), mock.patch.object(io, "open", deny):
            items, result = self.items(repo="owner/name", lanes=str(lanes), out=out, now=NOW)
        self.assertEqual((items["low_redo_rate"]["status"], result["transient"]), ("unknown", True))
        items, result = self.items(repo="owner/name", lanes=str(lanes), out=out, now=NOW)
        self.assertEqual((result["reused"], items["low_redo_rate"]["status"]), (False, "yes"))

    def test_entry_limit_stops_the_enumeration(self):
        self.write({f"{number}.py": "" for number in range(5)})
        real, pulled = os.scandir, []

        @contextlib.contextmanager
        def counted(folder):
            with real(folder) as found:
                yield (pulled.append(entry) or entry for entry in found)

        with mock.patch.object(os, "scandir", counted):
            complete = subject.scan(self.root, {**PARAMS, "graph": {**PARAMS["graph"], "max_entries": 1}})[1]
        self.assertEqual((complete, len(pulled)), (False, 2))

    def test_clean_worktree_merged_by_squash_is_not_loose_work(self):
        self.repository()
        self.git("checkout", "-q", "-b", "feature/x")
        self.commit("two")
        tip = subprocess.run(["git", "-C", str(self.root), "rev-parse", "HEAD"], check=True, capture_output=True,
                             text=True).stdout.strip()
        merged = [{"state": "MERGED", "headRefName": "feature/x", "headRefOid": tip, "isCrossRepository": False}]
        item = self.items(repo="owner/name", gh=fake_gh(branch_prs=merged))[0]["no_loose_work"]
        self.assertEqual(item["status"], "yes", item["evidence"])

    def test_incomplete_listing_is_not_reused(self):
        self.repository()
        out, real = self.temp / "out", os.scandir

        def deny(folder):
            if Path(folder) == self.root / "src":
                raise PermissionError("denied")
            return real(folder)

        with mock.patch.object(os, "scandir", deny):
            self.items(repo="owner/name", out=out, now=NOW)
        items, result = self.items(repo="owner/name", out=out, now=NOW)
        self.assertEqual((result["reused"], items["ci_runs_tests"]["status"]), (False, "yes"))


if __name__ == "__main__":
    unittest.main()
