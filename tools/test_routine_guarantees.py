"""Guarantees of every command: output caps, read-only calls and no token in the output."""

import contextlib
import io
import json
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import routine  # noqa: E402
from routine_testkit import SHA, cp  # noqa: E402


TOKEN = "token-that-must-not-be-printed"
COMMANDS = (["threads", "1"], ["ci", "1"], ["lanes"], ["issues"], ["orient", "."])


def fake_cli(cmd, env=None, cwd=None):
    """Answer every gh and git call with output far over both caps."""
    long = "x" * 300

    def rows(make):
        return cp("\n".join(json.dumps(make(i)) for i in range(1, 101)))

    if cmd[0] == "git":
        if "worktree" in cmd:
            return cp("".join(f"worktree /w/{long}{i}\nHEAD abc12345\nbranch refs/heads/b{i}\n\n" for i in range(100)))
        if "diff" in cmd:
            return cp(f" {long} | 1 +\n" * 100)
        if "--show-current" in cmd:
            return cp("")
        if "rev-list" in cmd:
            return cp("1\t2\n")
        return cp(f"1700000000 {long}\n")
    if cmd[1:3] == ["auth", "token"]:
        return cp(TOKEN + "\n")
    if cmd[1:3] == ["run", "view"]:
        return cp(f"##[error]{long}\n" * 100)
    url = cmd[2]
    if url == "graphql":
        return rows(lambda i: {"path": "a.py", "line": i, "author": "bot", "title": long})
    if url.endswith("/pulls/1"):
        return cp(SHA)
    if "/check-runs" in url:
        return rows(lambda i: {"name": f"{long}{i}", "id": i, "app": "a", "conclusion": "failure",
                               "url": f"https://github.com/o/r/actions/runs/5/job/{i}"})
    if "/issues" in url:
        return rows(lambda i: {"number": i, "title": long, "labels": []})
    return cp("")


def run_main(argv, fake):
    """Run main() with only the process boundary simulated; return (rc, stdout, stderr)."""
    out, err = io.StringIO(), io.StringIO()
    with mock.patch.object(routine, "_run", side_effect=fake), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = routine.main(argv)
    return rc, out.getvalue(), err.getvalue()


class OutputCaps(unittest.TestCase):
    def _assert_capped(self, text, lines, width):
        rows = text.rstrip("\n").split("\n")
        self.assertEqual(len(rows), lines)
        self.assertEqual(max(map(len, rows)), width)

    def test_every_command_is_capped_by_default(self):
        for argv in COMMANDS:
            with self.subTest(command=argv[0]):
                rc, out, _ = run_main(argv, fake_cli)
                self.assertEqual(rc, 0)
                self._assert_capped(out, 40, 200)

    def test_every_command_takes_both_caps(self):
        for argv in COMMANDS:
            with self.subTest(command=argv[0]):
                _, out, _ = run_main(argv + ["--lines", "8", "--width", "30"], fake_cli)
                self._assert_capped(out, 8, 30)

    def test_error_messages_are_capped(self):
        noise = ("e" * 300 + "\n") * 100
        failures = [(argv, lambda cmd: cmd[1:3] != ["auth", "token"]) for argv in COMMANDS]
        failures += [
            (["threads", "1"], lambda cmd: cmd[1:3] == ["auth", "token"]),
            (["ci", "1"], lambda cmd: "--paginate" in cmd),
            (["lanes"], lambda cmd: cmd[0] == "gh" and "api" in cmd),
            (["issues"], lambda cmd: "state=open" in " ".join(cmd)),
            (["orient", "."], lambda cmd: "log" in cmd or "rev-parse" in cmd and "--verify" not in cmd),
            (["orient", "."], lambda cmd: "diff" in cmd),
        ]
        for number, (argv, fails) in enumerate(failures):
            def fake(cmd, env=None, cwd=None, fails=fails):
                return cp(rc=1, stderr=noise) if fails(cmd) else fake_cli(cmd)

            for caps, lines, width in (([], 40, 200), (["--lines", "3", "--width", "30"], 3, 30)):
                with self.subTest(case=number, command=argv[0], lines=lines):
                    rc, _, err = run_main(argv + caps, fake)
                    self.assertEqual(rc, 1)
                    # main() reports a failed token request and only knows the default caps.
                    if number == len(COMMANDS):
                        self._assert_capped(err, 40, 200)
                    else:
                        self._assert_capped(err, lines, width)


class ReadOnlyByConstruction(unittest.TestCase):
    GIT_READS = (["worktree", "list"], ["status"], ["log"], ["rev-list"], ["branch", "--show-current"],
                 ["rev-parse"], ["merge-base"], ["diff"])

    def _assert_read_only(self, cmd):
        if cmd[0] == "git":
            args = cmd[2:] if cmd[1] == "--no-optional-locks" else self.fail(f"git may take locks: {cmd}")
            args = args[2:] if args[0] == "-C" else args
            self.assertTrue(any(args[:len(read)] == read for read in self.GIT_READS), cmd)
            return
        self.assertEqual(cmd[0], "gh")
        if cmd[1:] == ["auth", "token"] or cmd[1:3] == ["run", "view"]:
            return
        self.assertEqual(cmd[1], "api", cmd)
        self.assertFalse({"-X", "--method", "--input", "--field", "--raw-field"} & set(cmd), cmd)
        if cmd[2] == "graphql":
            query = next(arg for arg in cmd if arg.startswith("query="))
            self.assertTrue(query.startswith("query=query("), query)
            self.assertNotIn("mutation", query)
        else:
            # A field would turn a REST request into a POST.
            self.assertFalse({"-f", "-F"} & set(cmd), cmd)

    def test_commands_only_read_and_never_print_the_token(self):
        seen = []

        def fake(cmd, env=None, cwd=None):
            seen.append(cmd)
            return fake_cli(cmd)

        for argv in (*COMMANDS, ["ci", "5", "--run"]):
            with self.subTest(command=argv):
                seen.clear()
                _, out, err = run_main(argv, fake)
                self.assertTrue(seen)
                for cmd in seen:
                    self._assert_read_only(cmd)
                self.assertNotIn(TOKEN, out + err)


if __name__ == "__main__":
    unittest.main()
