"""The reader that splits a workflow into its header and its jobs."""

import re
import tempfile
import unittest
from pathlib import Path

from workflow_testkit import workflow_files, workflow_jobs, write_grants

ON = "on:\n  push:\n"
JOBS = "jobs:\n  a:\n    runs-on: x\n  b:\n    runs-on: y\n"
BODIES = {"a": "    runs-on: x", "b": "    runs-on: y"}


class WorkflowJobsTest(unittest.TestCase):
    def read(self, text, encoding="utf-8"):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "one.yml"
            path.write_text(text, encoding=encoding)
            return workflow_jobs(path)

    def assert_refused(self, text, line):
        with self.assertRaises(ValueError) as refused:
            self.read(text)
        self.assertIn("one.yml", str(refused.exception))
        self.assertIn(line, str(refused.exception))

    def test_the_present_workflows_keep_their_jobs(self):
        # A second reading, valid while `jobs:` is the last key of each workflow of the repository.
        for path in workflow_files():
            with self.subTest(path.name):
                header, body = path.read_text(encoding="utf-8").split("\njobs:\n")
                parts = re.split(r"(?m)^  ([\w-]+):\n", body.removesuffix("\n"))
                expected = {name: text.removesuffix("\n") for name, text in zip(parts[1::2], parts[2::2])}
                # The line break before the next name is not part of a body, and the last job has no next name.
                expected[parts[-2]] = parts[-1]
                self.assertEqual(workflow_jobs(path), (header, expected))

    def test_jobs_on_the_first_line_are_read(self):
        self.assertEqual(self.read(JOBS + ON), (ON.rstrip("\n"), BODIES))

    def test_the_header_is_the_same_in_any_order(self):
        for label, text in {"last": ON + "env:\n  A: b\n" + JOBS, "middle": ON + JOBS + "env:\n  A: b\n"}.items():
            with self.subTest(label):
                self.assertEqual(self.read(text), (ON + "env:\n  A: b", BODIES))

    def test_permissions_below_the_jobs_are_in_the_header(self):
        for start in ("", ON):
            with self.subTest(start):
                header, jobs = self.read(start + JOBS + "permissions:\n  statuses: write\n")
                self.assertEqual(write_grants(header), ["statuses"])
                self.assertEqual(jobs, BODIES)

    def test_the_utf8_mark_changes_nothing(self):
        for text in (ON + JOBS, JOBS + ON):
            with self.subTest(text):
                self.assertEqual(self.read(text, "utf-8-sig"), self.read(text))

    def test_a_quoted_top_level_key_is_refused(self):
        for key in ('"env":', "'env':", '"jobs":'):
            with self.subTest(key):
                self.assert_refused(f"{ON}{JOBS}{key}\n  A: b\n", key)

    def test_an_unknown_top_level_key_is_refused(self):
        for line in ("other:", "Env:", "env :", "env:x", "? env", "- a", "---", "}", "<<: *shared"):
            with self.subTest(line):
                self.assert_refused(f"{ON}{line}\n{JOBS}", line)

    def test_a_repeated_top_level_key_is_refused(self):
        self.assert_refused(f"{ON}{JOBS}{ON}", "on:")
        self.assert_refused(f"{ON}{JOBS}{JOBS}", "jobs:")

    def test_a_file_without_a_block_of_jobs_is_refused(self):
        self.assert_refused(ON, "jobs")
        self.assert_refused(f"{ON}jobs: {{a: {{}}}}\n", "jobs: {a")

    def test_comments_and_empty_lines_are_not_keys(self):
        header, jobs = self.read(f"# first\n\n{ON}\n# note: a\n{JOBS.replace('jobs:', 'jobs: # all')}")
        self.assertEqual(header, f"# first\n\n{ON}\n# note: a")
        self.assertEqual(jobs, BODIES)

    def test_a_job_key_with_a_comment_is_a_job(self):
        for label, old in {"first": "  a:", "middle": "  b:"}.items():
            with self.subTest(label):
                text = ON + JOBS.replace(old, f"{old} # note") + "  c:\n    runs-on: z\n"
                self.assertEqual(self.read(text)[1], {**BODIES, "c": "    runs-on: z"})

    def test_a_job_with_another_indent_is_refused(self):
        self.assert_refused(f"{ON}jobs:\n    a:\n        runs-on: x\n", "one.yml:4:     a:")
        for line in (" c:", "   c:", "    c:\n        runs-on: z", "\tc:", "  \tc:"):
            with self.subTest(line):
                self.assert_refused(f"{ON}jobs:\n{line}\n  a:\n    runs-on: x\n", line.split("\n")[0])
        for line in (" c:", "   c:", "\tc:", "  \tc:"):
            with self.subTest(line, place="after a job"):
                self.assert_refused(f"{ON}{JOBS}{line}\n    runs-on: z\n", f"one.yml:8: {line}")

    def test_a_job_key_that_is_not_plain_is_refused(self):
        keys = ('"c":', "'c':", '"\\x63":', "c :", "c:# note", "c: {runs-on: z}", "c: &c", "1c:", "? c", "- c", "<<: *c")
        for line in keys:
            with self.subTest(line):
                self.assert_refused(f"{ON}{JOBS}  {line}\n    runs-on: z\n", f"one.yml:8:   {line}")

    def test_a_repeated_job_is_refused(self):
        self.assert_refused(f"{ON}{JOBS}  a:\n    runs-on: z\n", "one.yml:8:   a:")

    def test_jobs_without_any_job_are_refused(self):
        for body in ("", "  # a:\n\n"):
            with self.subTest(body):
                self.assert_refused(f"{ON}jobs:\n{body}", "one.yml:3: jobs:")

    def test_a_key_of_a_job_that_is_not_plain_is_refused(self):
        for line in ('"env":', "'if': x", '"\\x65nv":', "needs : a", "? env", "<<: *c", "\tenv:", "runs-on: z"):
            with self.subTest(line):
                self.assert_refused(f"{ON}{JOBS}    {line}\n", f"one.yml:8:     {line}")

    def test_the_keys_of_a_job_with_another_indent_are_refused(self):
        self.assert_refused(f"{ON}{JOBS}  c:\n      runs-on: z\n", "one.yml:9:       runs-on: z")

    def test_comments_and_deeper_lines_of_a_job_are_kept(self):
        body = "    # note\n\n  # other: b\n    runs-on: x\n    steps:\n      - run: |\n          \"env\":\n          \tb"
        self.assertEqual(self.read(f"{ON}jobs:\n  # first\n  a:\n{body}\n")[1], {"a": body})


if __name__ == "__main__":
    unittest.main()
