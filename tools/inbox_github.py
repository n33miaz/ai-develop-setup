"""GitHub conditions of inbox items, asked through the `gh` CLI. Behaviour: `docs/inbox.md`."""

import json
import os
import re
import shutil
import subprocess

# Kind of condition -> segment of the REST path.
KINDS = {"pr_merged": "pulls", "issue_closed": "issues"}
REPOSITORY = re.compile(r"[A-Za-z0-9][A-Za-z0-9-]{0,38}/(?!\.\.?$)[A-Za-z0-9._-]{1,100}")
REFERENCE = re.compile(r"([^#]+)#([1-9][0-9]{0,8})")


class CheckError(Exception):
    """The condition could not be evaluated."""


def _validate(repo, number):
    if not isinstance(repo, str) or not REPOSITORY.fullmatch(repo):
        raise CheckError("the repository must be OWNER/NAME")
    if isinstance(number, bool) or not isinstance(number, int) or not 0 < number < 10**9:
        raise CheckError("the number must be a positive integer")


def build(kind, reference):
    """The stored form of a condition given as `OWNER/NAME#NUMBER`."""
    found = REFERENCE.fullmatch(reference)
    if not found:
        raise CheckError("expected OWNER/NAME#NUMBER: %s" % reference)
    repo, number = found.group(1), int(found.group(2))
    _validate(repo, number)
    return {"github": kind, "repo": repo, "number": number}


def stored(check):
    """Whether `check` has the shape of a GitHub condition; the values are validated before use."""
    number = check.get("number")
    return (
        check.get("github") in list(KINDS)
        and isinstance(check.get("repo"), str)
        and isinstance(number, int)
        and not isinstance(number, bool)
    )


def _program(name):
    found = shutil.which(name)
    # A relative hit comes from the current folder; batch files would go through a shell.
    if not found or not os.path.isabs(found) or found.lower().endswith((".bat", ".cmd")):
        raise CheckError("GitHub CLI not found: %s" % name)
    return found


def passes(check, settings):
    repo, number = check["repo"], check["number"]
    _validate(repo, number)
    command = settings["gh_command"]
    endpoint = "repos/%s/%s/%d" % (repo, KINDS[check["github"]], number)
    arguments = [_program(command[0]), *command[1:], "api", "--method", "GET", "--hostname", "github.com", endpoint]
    timeout = settings["gh_timeout_seconds"]
    try:
        result = subprocess.run(
            arguments,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=timeout,
            env={**os.environ, "GH_PROMPT_DISABLED": "1", "GH_NO_UPDATE_NOTIFIER": "1"},
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    except subprocess.TimeoutExpired:
        raise CheckError("gh took more than %d s" % timeout) from None
    except OSError as error:
        raise CheckError("gh did not start: %s" % error) from None
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise CheckError("gh failed with code %d: %s" % (result.returncode, detail))
    try:
        answer = json.loads(result.stdout)
        if answer["number"] != number:
            raise ValueError
        if check["github"] == "pr_merged":
            done = answer["merged"]
        else:
            # The issues endpoint answers for pull requests too.
            if "pull_request" in answer:
                raise CheckError("%s#%d is a pull request, not an issue" % (repo, number))
            done = {"open": False, "closed": True}[answer["state"]]
        if not isinstance(done, bool):
            raise ValueError
    except (ValueError, KeyError, TypeError):
        raise CheckError("gh returned unexpected output") from None
    return done
