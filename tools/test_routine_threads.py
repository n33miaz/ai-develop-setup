"""The threads command: unresolved review threads, titles and severities."""

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import cp, run_cli  # noqa: E402


class ThreadsParsing(unittest.TestCase):
    """Tests for threads command JSON parsing."""

    def test_parse_thread_json(self):
        """Simulate parsing a thread from gh API response."""
        thread_json = json.dumps({
            "path": "src/main.rs",
            "line": 42,
            "author": "reviewer",
            "severity": "ERROR",
            "title": "This function is too complex"
        })
        thread = json.loads(thread_json)
        path = thread.get("path", "?")
        line_num = thread.get("line", "?")
        author = thread.get("author", "?")
        severity = thread.get("severity", "NONE")
        title = thread.get("title", "").splitlines()[0] if thread.get("title") else ""
        formatted = f"{path}:{line_num} [{author}] {severity}: {title}"
        self.assertEqual(formatted, "src/main.rs:42 [reviewer] ERROR: This function is too complex")

    def test_parse_thread_missing_fields(self):
        """Test parsing with missing optional fields."""
        thread_json = json.dumps({
            "path": "src/lib.rs",
        })
        thread = json.loads(thread_json)
        path = thread.get("path", "?")
        line_num = thread.get("line", "?")
        author = thread.get("author", "?")
        severity = thread.get("severity", "NONE")
        title = thread.get("title", "").splitlines()[0] if thread.get("title") else ""
        formatted = f"{path}:{line_num} [{author}] {severity}: {title}"
        self.assertEqual(formatted, "src/lib.rs:? [?] NONE: ")


class ThreadsCommand(unittest.TestCase):
    def test_graphql_paginated_and_formatted(self):
        node = {"path": "a.py", "line": 7, "author": "rev", "title": "High: broken\nmore"}
        rc, out, _, calls = run_cli(routine.cmd_threads, ["928"], lambda a: cp(json.dumps(node) + "\n"))
        self.assertEqual(rc, 0)
        self.assertEqual(calls[0][:2], ["api", "graphql"])
        self.assertIn("--paginate", calls[0])
        self.assertIn("reviewThreads", " ".join(calls[0]))
        self.assertEqual(out.strip(), "a.py:7 [rev] HIGH: High: broken")

    def test_null_line_and_error_exit(self):
        node = {"path": "a.py", "line": None, "author": None, "title": None}
        _, out, _, _ = run_cli(routine.cmd_threads, ["928"], lambda a: cp(json.dumps(node)))
        self.assertIn("a.py:? [?] NONE:", out)
        rc, _, _, _ = run_cli(routine.cmd_threads, ["928"], lambda a: cp(rc=1, stderr="x"))
        self.assertEqual(rc, 1)

    def test_jq_filter_selects_unresolved_only(self):
        self.assertIn("isResolved == false", routine.THREADS_JQ)
        self.assertNotIn(" if ", routine.THREADS_JQ)


class ThreadTitles(unittest.TestCase):
    def _threads(self, body):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": body}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1"], lambda a: cp(json.dumps(node)))
        return out.strip()

    def test_leading_html_comments_are_skipped(self):
        for body in (
            "<!-- cubic:v=1 -->\n<!-- metadata:{\"confidence\":9} -->\nP1: real title\nmore",
            "<!-- spans\ntwo lines -->\n\nP1: real title",
        ):
            with self.subTest(body=body):
                self.assertEqual(self._threads(body), "a.py:1 [bot] P1: P1: real title")

    def test_priority_labels_are_severities(self):
        for label in ("P0", "P1", "P2", "P3"):
            with self.subTest(label=label):
                self.assertEqual(self._threads(f"{label}: x"), f"a.py:1 [bot] {label}: {label}: x")

    def test_comment_only_body_has_empty_title(self):
        self.assertEqual(self._threads("<!-- only -->"), "a.py:1 [bot] NONE:")

    def test_comment_inside_title_is_kept(self):
        self.assertEqual(self._threads("Low: drop `<!-- x -->`"), "a.py:1 [bot] LOW: Low: drop `<!-- x -->`")


class ThreadSeverity(unittest.TestCase):
    ICON = ('<picture><img src="https://storage.example.com/review-comment-icons-v1/amber-16.svg" width="16" '
            'height="16" align="absmiddle" alt=""></picture>')

    def _threads(self, body):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": body}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1"], lambda a: cp(json.dumps(node)))
        return out.strip()

    def test_label_line_gives_the_severity_and_the_next_bold_line_the_title(self):
        for label in ("Critical", "Major", "Minor", "Trivial"):
            for note in ("", "<!-- reachability -->\n\n"):
                with self.subTest(label=label, note=note):
                    body = (f"<!-- generated:v1 -->\n\n**{self.ICON} {label}** · **Functional Correctness** · "
                            f"**Low value**\n\n{note}**Use the `send` date, not the start date.**\n\n"
                            "If the command starts before midnight, **it repeats**.\n")
                    self.assertEqual(self._threads(body),
                                     f"a.py:1 [bot] {label.upper()}: Use the `send` date, not the start date.")

    def test_label_forms_are_severities(self):
        for headline, severity in (
            ("_\U0001f534 Critical_", "CRITICAL"),
            ("_\u26a0\ufe0f Potential issue_ | _\U0001f7e0 Major_", "MAJOR"),
            ("[High] broken", "HIGH"),
            ("**Medium** broken", "MEDIUM"),
            ("Severity: low", "LOW"),
            ("High severity: broken", "HIGH"),
            ("nit - rename", "NIT"),
            ("**<sub><sub>![P1 Badge](https://example.com/P1)</sub></sub> broken**", "P1"),
        ):
            with self.subTest(headline=headline):
                self.assertIn(f"] {severity}: ", self._threads(headline))

    def test_severity_words_in_prose_are_not_labels(self):
        for title in ("Allow low latency mode", "Critical section is never released", "low-latency mode breaks",
                      "Return info about `high` load"):
            with self.subTest(title=title):
                self.assertEqual(self._threads(title), f"a.py:1 [bot] NONE: {title}")

    def test_separator_inside_a_title_does_not_replace_it(self):
        self.assertEqual(self._threads("P2: `a | b` fails\n\n**Suggested fix**"), "a.py:1 [bot] P2: P2: `a | b` fails")

    def test_titles_keep_code_and_type_parameters(self):
        for title in ("P2: `<img>` needs a label", "P2: return Vec<T> here"):
            with self.subTest(title=title):
                self.assertEqual(self._threads(title), f"a.py:1 [bot] P2: {title}")


class ThreadsOfSeveralPrs(unittest.TestCase):
    def test_each_line_names_its_pr(self):
        node = {"path": "a.py", "line": 1, "author": "bot", "title": "High: x"}
        _, out, _, _ = run_cli(routine.cmd_threads, ["1", "o/r#2"], lambda a: cp(json.dumps(node)))
        self.assertEqual(out.splitlines(), [
            f"{routine.GITHUB_REPO}#1 a.py:1 [bot] HIGH: High: x",
            "o/r#2 a.py:1 [bot] HIGH: High: x",
        ])


if __name__ == "__main__":
    unittest.main()
