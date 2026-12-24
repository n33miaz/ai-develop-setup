"""Fetch the review data of one pull request through `gh` and gate on the configured reviewers.

Only reads: every call is one GraphQL query. An incomplete answer is an error, never a pass.
Verdicts, exit codes and configuration are those of `tools/pr_reviewers.py`; see
`docs/pr-reviewers.md`.

  python tools/check_pr_reviewers.py NUMBER [--repo OWNER/NAME] [--config FILE]
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

import pr_reviewers
from machine_facts import find_program

HEADER = ("createdAt", "headRefOid", "reviewDecision")
COMMIT = ("oid", "committedDate", "statusCheckRollup")
PAGE = "totalCount pageInfo { hasNextPage endCursor }"
# Field of the pull request -> selection of each node.
CONNECTIONS = {
    "reviews": "author { login } state",
    "comments": "author { login } body",
    "reviewThreads": "path comments(first: 1) { nodes { author { login } body createdAt } }",
}
CHECKS = (
    "__typename ... on CheckRun { name status conclusion startedAt }"
    " ... on StatusContext { context state createdAt }"
)
CHECK_KEYS = {
    "CheckRun": ("name", "status", "conclusion", "startedAt"),
    "StatusContext": ("context", "state", "createdAt"),
}


def query(selection):
    return (
        "query($owner: String!, $name: String!, $number: Int!, $size: Int!, $cursor: String) {"
        " repository(owner: $owner, name: $name) { pullRequest(number: $number) {"
        f" {' '.join(HEADER)} {selection} }} }} }}"
    )


def connection(field, nodes):
    return f"{field}(first: $size, after: $cursor) {{ {PAGE} nodes {{ {nodes} }} }}"


def require(item, keys, where):
    if not isinstance(item, dict):
        raise ValueError(f"incomplete response: {where} is missing")
    missing = [key for key in keys if key not in item]
    if missing:
        raise ValueError(f"incomplete response: {where} has no {missing}")
    return item


def require_text(item, keys, where):
    for key in keys:
        if not isinstance(require(item, keys, where)[key], str):
            raise ValueError(f"incomplete response: {where} has no {key}")
    return item


class Client:
    """Runs GraphQL queries for one pull request."""

    def __init__(self, number, repo=None, gh="gh", timeout=60, page_size=100):
        self.program = find_program(gh)
        if not self.program:
            raise ValueError(f"program not found: {gh}")
        self.timeout = timeout
        # gh replaces the placeholders with the repository of the current folder.
        owner, name = repo.split("/") if repo else ("{owner}", "{repo}")
        # -F fills the placeholders; -f keeps an all-digit name a string.
        flag = "-f" if repo else "-F"
        self.variables = [flag, f"owner={owner}", flag, f"name={name}"]
        self.variables += ["-F", f"number={number}", "-F", f"size={page_size}"]

    def pull_request(self, text, cursor=None):
        argv = [self.program, "api", "graphql", "-f", f"query={text}", *self.variables]
        if cursor is not None:
            argv += ["-f", f"cursor={cursor}"]
        done = subprocess.run(
            argv,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=self.timeout,
            encoding="utf-8",
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        if done.returncode != 0:
            raise ValueError(f"gh failed with code {done.returncode}: {(done.stderr or '').strip()}")
        payload = require(json.loads(done.stdout), ("data",), "response")
        if payload.get("errors"):
            raise ValueError("incomplete response: gh returned errors")
        repository = require(payload["data"], ("repository",), "data")["repository"]
        pull = require(repository, ("pullRequest",), "repository")["pullRequest"]
        return require(pull, HEADER, "pull request")


def read_all(client, text, pick):
    """Header of the pull request and every node of the connection `pick` finds in it."""
    header, total, nodes, cursor = None, None, [], None
    while True:
        pull = client.pull_request(text, cursor)
        current = {key: pull[key] for key in HEADER}
        page = pick(pull)
        if page is None and header is None:
            return current, []
        require(page, ("totalCount", "pageInfo", "nodes"), "page")
        info = require(page["pageInfo"], ("hasNextPage", "endCursor"), "page info")
        if not isinstance(page["nodes"], list) or not isinstance(info["hasNextPage"], bool):
            raise ValueError("incomplete response: page is malformed")
        if header is not None and (current, page["totalCount"]) != (header, total):
            raise ValueError("the pull request changed while it was read; run again")
        header, total = current, page["totalCount"]
        nodes += page["nodes"]
        if not info["hasNextPage"]:
            break
        if not page["nodes"] or not info["endCursor"] or info["endCursor"] == cursor:
            raise ValueError("truncated response: the next page cannot be reached")
        cursor = info["endCursor"]
    if len(nodes) != total:
        raise ValueError(f"truncated response: read {len(nodes)} of {total} items")
    return header, nodes


def read_checks(client):
    """Header, date of the head commit and its checks in the shape of `gh pr view`."""
    selection = (
        "commits(last: 1) { nodes { commit { oid committedDate statusCheckRollup { "
        + connection("contexts", CHECKS)
        + " } } } }"
    )
    commits = {}

    def pick(pull):
        found = require(pull.get("commits"), ("nodes",), "commits")["nodes"]
        if not isinstance(found, list) or len(found) != 1:
            raise ValueError("incomplete response: head commit is missing")
        commit = require(require(found[0], ("commit",), "commit")["commit"], COMMIT, "commit")
        if commit["oid"] != pull["headRefOid"]:
            raise ValueError("the pull request changed while it was read; run again")
        commits["date"] = commit["committedDate"]
        rollup = commit["statusCheckRollup"]
        # A null rollup means the commit has no check at all.
        return None if rollup is None else require(rollup, ("contexts",), "checks")["contexts"] or {}

    header, nodes = read_all(client, query(selection), pick)
    checks = []
    for node in nodes:
        kind = require(node, ("__typename",), "check")["__typename"]
        if kind not in CHECK_KEYS:
            raise ValueError(f"unknown check type: {kind}")
        require(node, CHECK_KEYS[kind], "check")
        require_text(node, CHECK_KEYS[kind][:2], "check")
        checks.append({**node, "startedAt": node["createdAt"]} if kind == "StatusContext" else node)
    return header, commits["date"], checks


def check_nodes(field, nodes):
    for node in nodes:
        if field == "reviewThreads":
            comments = require(require(node, ("path", "comments"), field)["comments"], ("nodes",), field)["nodes"]
            if not comments:
                raise ValueError("incomplete response: a review thread has no comment")
            # Only the first comment carries the severity.
            require_text(comments[0], ("body", "createdAt"), field)
            require(comments[0], ("author",), field)
        else:
            require_text(node, ("state",) if field == "reviews" else ("body",), field)
            # A null author is a deleted account.
            require(node, ("author",), field)


def fetch(client):
    """Input of `pr_reviewers.evaluate` for one pull request."""
    header, last_commit, checks = read_checks(client)
    pull = {
        "createdAt": header["createdAt"],
        "lastCommitAt": last_commit,
        "statusCheckRollup": checks,
        # Null means that no review decision applies; `gh pr view` prints it as an empty string.
        "reviewDecision": header["reviewDecision"] or "",
    }
    for field, selection in CONNECTIONS.items():
        current, nodes = read_all(client, query(connection(field, selection)), lambda found: found.get(field) or {})
        if current != header:
            raise ValueError("the pull request changed while it was read; run again")
        check_nodes(field, nodes)
        pull[field] = nodes
    return pull


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("must be 1 or more")
    return number


def page_size(value):
    number = positive(value)
    if number > 100:
        raise argparse.ArgumentTypeError("must be 100 or less")
    return number


def repository(value):
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", value, re.ASCII):
        raise argparse.ArgumentTypeError("must be OWNER/NAME")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("number", type=positive)
    parser.add_argument("--repo", type=repository, help="OWNER/NAME; default: repository of the current folder")
    parser.add_argument("--config", type=Path, default=pr_reviewers.CONFIG)
    parser.add_argument("--gh", default="gh", help="program name or absolute path")
    parser.add_argument("--timeout", type=positive, default=60, help="seconds for each call")
    parser.add_argument("--page-size", type=page_size, default=100, help="items for each call, up to 100")
    args = parser.parse_args(argv)
    try:
        config = pr_reviewers.load_config(args.config)
        client = Client(args.number, args.repo, args.gh, args.timeout, args.page_size)
        return pr_reviewers.report(fetch(client), config)
    except (*pr_reviewers.INPUT_ERRORS, subprocess.SubprocessError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
