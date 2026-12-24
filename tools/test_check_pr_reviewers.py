import contextlib
import io
import json
import re
import subprocess
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

import check_pr_reviewers as gate

HEAD = "a" * 40
CONFIG = """
review_required = %s
wait_minutes = 15
[[reviewers]]
name = "bot"
login = 'review-bot'
check = 'bot-check'
done = "check"
blocking_severity = ['\\bcritical\\b']
"""


def ago(minutes):
    return (datetime.now(timezone.utc) - timedelta(minutes=minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")


def check(name="bot-check", conclusion="SUCCESS"):
    run = {"__typename": "CheckRun", "name": name, "status": "COMPLETED"}
    return {**run, "conclusion": conclusion, "startedAt": ago(1)}


def comment(body="hello", login="someone"):
    return {"author": {"login": login}, "body": body}


def thread(body="critical: data loss", login="review-bot"):
    return {"path": "a.py", "comments": {"nodes": [{**comment(body, login), "createdAt": ago(1)}]}}


class FakeGh:
    """Answers the GraphQL calls from memory, page by page; `edit(field, page_number, data)` can damage one."""

    def __init__(self, opened=60, checks=(), reviews=(), comments=(), threads=(), edit=None):
        self.header = {"createdAt": ago(opened), "headRefOid": HEAD, "reviewDecision": None}
        self.items = {
            "contexts": list(checks),
            "reviews": list(reviews),
            "comments": list(comments),
            "reviewThreads": list(threads),
        }
        self.edit = edit
        self.committed = ago(opened)
        self.calls = []

    def __call__(self, argv, **options):
        self.calls.append(argv)
        values = dict(part.split("=", 1) for part in argv if "=" in part and not part.startswith("-"))
        fields = re.findall(r"(\w+)\(first: \$size", values["query"])
        if len(fields) > 1:
            return self.answer(argv, "totals", 1, {name: {"totalCount": len(self.items[name])} for name in fields})
        field = fields[0]
        items, start, size = self.items[field], int(values.get("cursor", 0)), int(values["size"])
        end = min(start + size, len(items))
        page = {
            "totalCount": len(items),
            "pageInfo": {"hasNextPage": end < len(items), "endCursor": str(end) if items else None},
            "nodes": items[start:end],
        }
        return self.answer(argv, field, start // size + 1, {field: page})

    def answer(self, argv, field, number, parts):
        pull = {**self.header, **parts}
        if "contexts" in parts:
            contexts = pull.pop("contexts")
            rollup = {"contexts": contexts} if contexts["totalCount"] else None
            commit = {"oid": HEAD, "committedDate": self.committed, "statusCheckRollup": rollup}
            pull["commits"] = {"nodes": [{"commit": commit}]}
        data = {"data": {"repository": {"pullRequest": pull}}}
        if self.edit:
            self.edit(field, number, data)
        return subprocess.CompletedProcess(argv, 0, json.dumps(data), "")


class CommandTest(unittest.TestCase):
    def run_gate(self, gh, *extra, required=False, config=None):
        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "reviewers.toml"
            path.write_text(config or CONFIG % str(required).lower(), encoding="utf-8")
            with (
                mock.patch.object(gate, "find_program", return_value="gh"),
                mock.patch.object(gate.subprocess, "run", side_effect=gh),
                contextlib.redirect_stdout(out),
                contextlib.redirect_stderr(err),
            ):
                code = gate.main(["7", "--config", str(path), *extra])
        return code, json.loads(out.getvalue()) if out.getvalue() else None, err.getvalue()

    def assert_verdict(self, gh, code, verdict, state, **options):
        got, result, error = self.run_gate(gh, **options)
        self.assertEqual((got, error), (code, ""))
        self.assertEqual((result["verdict"], result["reviewers"]), (verdict, {"bot": state}))

    def assert_refused(self, gh, message, *extra):
        code, result, error = self.run_gate(gh, *extra)
        self.assertEqual((code, result), (2, None))
        self.assertIn(message, error)


class Verdicts(CommandTest):
    def test_blocking_finding_holds(self):
        self.assert_verdict(FakeGh(checks=[check()], threads=[thread()]), 1, "held", "done")

    def test_changes_requested_holds(self):
        gh = FakeGh(checks=[check()])
        gh.header["reviewDecision"] = "CHANGES_REQUESTED"
        self.assert_verdict(gh, 1, "held", "done")

    def test_completed_check_passes(self):
        self.assert_verdict(FakeGh(opened=1, checks=[check()]), 0, "pass", "done", required=True)

    def test_no_signal_inside_window_waits(self):
        self.assert_verdict(FakeGh(opened=1), 1, "waiting", "waiting")

    def test_no_signal_after_window_is_skipped(self):
        self.assert_verdict(FakeGh(), 0, "pass", "skipped")

    def test_required_review_missing_blocks(self):
        self.assert_verdict(FakeGh(), 1, "missing", "skipped", required=True)

    def test_status_context_is_read(self):
        status = {"__typename": "StatusContext", "context": "bot-check", "state": "SUCCESS", "createdAt": ago(1)}
        self.assert_verdict(FakeGh(checks=[status]), 0, "pass", "done", required=True)

    def test_blocking_finding_on_the_last_page_holds(self):
        gh = FakeGh(checks=[check()], threads=[thread("minor")] * 4 + [thread()])
        code, result, _ = self.run_gate(gh, "--page-size", "2")
        self.assertEqual((code, result["held_by"]), (1, ["bot"]))
        # Three pages and the final check of the totals.
        self.assertEqual(sum("reviewThreads" in str(argv) for argv in gh.calls), 4)

    def test_deleted_account_does_not_break_the_read(self):
        ghost = {"author": None, "body": "bye"}
        self.assert_verdict(FakeGh(checks=[check()], comments=[ghost]), 0, "pass", "done")


class Refusals(CommandTest):
    def test_short_page_is_truncated(self):
        def drop(field, number, data):
            if field == "reviewThreads":
                data["data"]["repository"]["pullRequest"][field]["nodes"].pop()

        self.assert_refused(FakeGh(threads=[thread(), thread()], edit=drop), "truncated response: read 1 of 2")

    def test_unreachable_next_page_is_truncated(self):
        for cursor in (None, "", "2"):

            def stop(field, number, data):
                if field == "comments":
                    info = data["data"]["repository"]["pullRequest"][field]["pageInfo"]
                    info.update(hasNextPage=True, endCursor=cursor)

            with self.subTest(cursor=cursor):
                gh = FakeGh(comments=[comment()] * 4, edit=stop)
                self.assert_refused(gh, "truncated response", "--page-size", "2")

    def test_endless_pagination_is_refused(self):
        cases = ((4, "more pages than the declared total"), (100, "truncated response"))
        for total, message in cases:

            def cycle(field, number, data):
                self.assertLess(len(gh.calls), 10, "the read does not stop")
                if field == "comments":
                    page = data["data"]["repository"]["pullRequest"][field]
                    page["totalCount"] = total
                    page["pageInfo"] = {"hasNextPage": True, "endCursor": "2" if number == 1 else "0"}

            with self.subTest(total=total):
                gh = FakeGh(comments=[comment()] * 4, edit=cycle)
                self.assert_refused(gh, message, "--page-size", "2")

    def test_author_without_login_is_refused(self):
        for author in ({}, {"login": None}, {"login": ""}, "review-bot"):
            damaged = {
                "reviews": {"author": author, "state": "COMMENTED"},
                "comments": {**comment(), "author": author},
                "threads": thread(),
            }
            damaged["threads"]["comments"]["nodes"][0]["author"] = author
            for field, node in damaged.items():
                with self.subTest(field=field, author=author):
                    self.assert_refused(FakeGh(checks=[check()], **{field: [node]}), "incomplete response")

    def test_truncated_checks_are_refused(self):
        def drop(field, number, data):
            if field == "contexts":
                node = data["data"]["repository"]["pullRequest"]["commits"]["nodes"][0]
                node["commit"]["statusCheckRollup"]["contexts"]["nodes"].pop()

        self.assert_refused(FakeGh(checks=[check(), check("other")], edit=drop), "truncated response")

    def test_missing_parts_are_refused(self):
        for field in ("reviews", "comments", "reviewThreads"):
            for value in (None, {}, {"totalCount": 0, "nodes": []}, {"totalCount": 1, "nodes": [None]}):

                def damage(current, number, data):
                    if current == field:
                        page = data["data"]["repository"]["pullRequest"]
                        page[field] = {**page[field], **value} if value and value["totalCount"] else value

                with self.subTest(field=field, value=value):
                    self.assert_refused(FakeGh(edit=damage), "incomplete response")

    def test_missing_pull_request_or_header_is_refused(self):
        def no_pull(field, number, data):
            data["data"]["repository"]["pullRequest"] = None

        def no_decision(field, number, data):
            del data["data"]["repository"]["pullRequest"]["reviewDecision"]

        for edit in (no_pull, no_decision):
            with self.subTest(edit.__name__):
                self.assert_refused(FakeGh(edit=edit), "incomplete response")

    def test_partial_data_with_errors_is_refused(self):
        def add_error(field, number, data):
            data["errors"] = [{"message": "timeout"}]

        self.assert_refused(FakeGh(checks=[check()], edit=add_error), "gh returned errors")

    def test_empty_thread_and_unknown_check_are_refused(self):
        self.assert_refused(FakeGh(threads=[{"path": "a.py", "comments": {"nodes": []}}]), "thread has no comment")
        self.assert_refused(FakeGh(checks=[{"__typename": "Other"}]), "unknown check type")

    def test_push_during_the_read_is_refused(self):
        for moved in ("contexts", "comments"):

            def push(field, number, data):
                if field == moved:
                    data["data"]["repository"]["pullRequest"]["headRefOid"] = "b" * 40

            with self.subTest(moved=moved):
                self.assert_refused(FakeGh(checks=[check()], edit=push), "changed while it was read")

    def test_checks_of_another_commit_are_refused(self):
        def swap(field, number, data):
            if field == "contexts":
                data["data"]["repository"]["pullRequest"]["commits"]["nodes"][0]["commit"]["oid"] = "b" * 40

        self.assert_refused(FakeGh(checks=[check()], edit=swap), "changed while it was read")

    def test_total_that_changes_between_pages_is_refused(self):
        def grow(field, number, data):
            if field == "comments" and number == 2:
                data["data"]["repository"]["pullRequest"][field]["totalCount"] += 1

        gh = FakeGh(comments=[comment()] * 4, edit=grow)
        self.assert_refused(gh, "changed while it was read", "--page-size", "2")

    def test_change_after_a_connection_was_read_is_refused(self):
        added = {
            "contexts": check(),
            "reviews": {"author": {"login": "review-bot"}, "state": "COMMENTED"},
            "comments": comment("review in progress", "review-bot"),
            "reviewThreads": thread(),
        }
        for changed, node in added.items():

            def grow(field, number, data):
                if field == "reviewThreads":
                    gh.items[changed].append(node)

            with self.subTest(changed=changed):
                gh = FakeGh(edit=grow)
                self.assert_refused(gh, "changed while it was read")

    def test_push_after_the_last_page_is_refused(self):
        def push(field, number, data):
            if field == "reviewThreads":
                gh.header["headRefOid"] = "b" * 40

        gh = FakeGh(checks=[check()], edit=push)
        self.assert_refused(gh, "changed while it was read")

    def test_missing_total_is_refused(self):
        def damage(field, number, data):
            if field == "totals":
                data["data"]["repository"]["pullRequest"]["comments"] = None

        self.assert_refused(FakeGh(edit=damage), "incomplete response")

    def test_failing_gh_is_refused(self):
        done = subprocess.CompletedProcess
        answers = {
            "gh failed with code 1: not logged in": lambda argv, **_: done(argv, 1, "", "not logged in\n"),
            "timed out": mock.Mock(side_effect=subprocess.TimeoutExpired("gh", 60)),
            "error": lambda argv, **_: done(argv, 0, "not json", ""),
        }
        for message, answer in answers.items():
            with self.subTest(message):
                self.assert_refused(answer, message)

    def test_absent_gh_is_refused(self):
        err = io.StringIO()
        with mock.patch.object(gate, "find_program", return_value=None), contextlib.redirect_stderr(err):
            self.assertEqual(gate.main(["7"]), 2)
        self.assertIn("program not found: gh", err.getvalue())

    def test_invalid_config_is_refused_before_any_call(self):
        gh = FakeGh()
        self.assertEqual(self.run_gate(gh, config="reviewers = []")[0], 2)
        self.assertEqual(gh.calls, [])

    def test_oversized_wait_is_refused(self):
        config = (CONFIG % "false").replace("wait_minutes = 15", "wait_minutes = 1" + "0" * 400)
        code, result, error = self.run_gate(FakeGh(), config=config)
        self.assertEqual((code, result), (2, None))
        self.assertIn("error:", error)

    def test_invalid_arguments_exit_with_2(self):
        for argv in (["0"], ["x"], ["7", "--repo", "name"], ["7", "--repo", "a/b/c"], ["7", "--page-size", "101"]):
            with self.subTest(argv), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as raised:
                gate.main(argv)
            self.assertEqual(raised.exception.code, 2)


class Calls(CommandTest):
    def test_every_call_is_a_query(self):
        gh = FakeGh(checks=[check()])
        self.run_gate(gh)
        self.assertEqual(len(gh.calls), 5)
        for argv in gh.calls:
            self.assertEqual(argv[:4], ["gh", "api", "graphql", "-f"])
            self.assertTrue(argv[4].startswith("query=query("))
            self.assertNotIn("mutation", argv[4])

    def test_repository_comes_from_the_option_or_the_folder(self):
        cases = (
            ([], ["-F", "owner={owner}", "-F", "name={repo}"]),
            (["--repo", "me/123"], ["-f", "owner=me", "-f", "name=123"]),
        )
        for extra, expected in cases:
            with self.subTest(extra):
                gh = FakeGh()
                self.run_gate(gh, *extra)
                self.assertEqual(gh.calls[0][5:9], expected)

    def test_default_configuration_passes_without_reviewers(self):
        config = gate.pr_reviewers.CONFIG.read_text(encoding="utf-8")
        code, result, _ = self.run_gate(FakeGh(opened=1), config=config)
        self.assertEqual((code, result["verdict"], result["reviewers"]), (0, "pass", {}))


if __name__ == "__main__":
    unittest.main()
