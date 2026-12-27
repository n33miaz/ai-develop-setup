"""Helpers shared by the routine command tests."""

import contextlib
import io
import subprocess
from unittest import mock

import routine


def cp(stdout="", rc=0, stderr=""):
    return subprocess.CompletedProcess([], rc, stdout=stdout, stderr=stderr)


def run_cli(fn, argv, responder):
    """Run a command with run_gh answered by responder(args); return (rc, stdout, stderr, calls)."""
    calls = []

    def fake(args, token=None, cwd=None):
        calls.append(args)
        return responder(args)

    out, err = io.StringIO(), io.StringIO()
    with mock.patch.object(routine, "get_gh_token", return_value="t"), \
            mock.patch.object(routine, "run_gh", side_effect=fake), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = fn(argv)
    return rc, out.getvalue(), err.getvalue(), calls


SHA = "7e3214a07c394866d3579213e99e90a70b2d37c3"
