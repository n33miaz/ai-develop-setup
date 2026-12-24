"""Verdict of the external pull request reviewers declared in `defaults/reviewers.toml`.

Reads one JSON file and never calls the network or writes to the pull request.
`tools/check_pr_reviewers.py` fetches the same data through `gh` instead.
Field reference: `docs/pr-reviewers.md`. Exit code: 0 pass, 1 hold, 2 invalid input.

  python tools/pr_reviewers.py PR.json [--config FILE]
"""

import argparse
import json
import math
import re
import sys
import tomllib
from datetime import datetime, timezone
from pathlib import Path

CONFIG = Path(__file__).resolve().parent.parent / "defaults" / "reviewers.toml"
TOP_KEYS = {"review_required", "wait_minutes", "reviewers"}
PATTERN_KEYS = ("login", "check", "skip_notice", "in_progress_notice")
LIST_KEYS = ("blocking_severity", "minor_severity")
REVIEWER_KEYS = {"name", "done", "request_comment", *PATTERN_KEYS, *LIST_KEYS}
PR_KEYS = ("createdAt", "lastCommitAt", "statusCheckRollup", "reviews", "comments", "reviewThreads", "reviewDecision")
NOT_STARTED = ("", "0001-01-01T00:00:00Z")
INPUT_ERRORS = (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError)


def compile_pattern(value, where):
    if not isinstance(value, str) or not value:
        raise ValueError(f"{where} must be a non-empty string")
    try:
        return re.compile(value, re.IGNORECASE | re.MULTILINE)
    except re.error as error:
        raise ValueError(f"{where} is not a valid pattern: {error}") from error


def parse_reviewer(raw):
    unknown = set(raw) - REVIEWER_KEYS
    if unknown:
        raise ValueError(f"unknown reviewer keys: {sorted(unknown)}")
    for key in ("name", "login", "done"):
        if not raw.get(key):
            raise ValueError(f"reviewer is missing '{key}'")
    if raw["done"] not in ("review", "check"):
        raise ValueError("done must be 'review' or 'check'")
    if raw["done"] == "check" and not raw.get("check"):
        raise ValueError("done = 'check' needs a 'check' pattern")
    reviewer = {"name": raw["name"], "done": raw["done"], "request_comment": raw.get("request_comment")}
    for key in PATTERN_KEYS:
        reviewer[key] = compile_pattern(raw[key], key) if key in raw else None
    for key in LIST_KEYS:
        values = raw.get(key, [])
        if not isinstance(values, list):
            raise ValueError(f"{key} must be a list")
        reviewer[key] = [compile_pattern(value, key) for value in values]
    return reviewer


def load_config(path=CONFIG):
    with open(path, "rb") as handle:
        raw = tomllib.load(handle)
    return _validate_config(raw)


def load_config_from_dict(raw):
    return _validate_config(raw)


def _validate_config(raw):
    if set(raw) != TOP_KEYS:
        raise ValueError(f"config needs exactly these keys: {sorted(TOP_KEYS)}")
    if not isinstance(raw["review_required"], bool):
        raise ValueError("review_required must be true or false")
    wait = raw["wait_minutes"]
    if isinstance(wait, bool) or not isinstance(wait, (int, float)) or wait < 0 or not math.isfinite(wait):
        raise ValueError("wait_minutes must be a finite number, zero or more")
    if not isinstance(raw["reviewers"], list):
        raise ValueError("reviewers must be a list")
    reviewers = [parse_reviewer(item) for item in raw["reviewers"]]
    seen = set()
    for r in reviewers:
        if r["name"] in seen:
            raise ValueError(f"duplicate reviewer name: {r['name']}")
        seen.add(r["name"])
    return {**raw, "reviewers": reviewers}


def parse_time(value):
    return datetime.fromisoformat(value)


def written_by(item, reviewer):
    # Full match: a look-alike account must not pass for the reviewer.
    login = (item.get("author") or {}).get("login") or ""
    return bool(reviewer["login"].fullmatch(login))


def run_state(check):
    """One of done, running, skipped or failed for a single check run or status."""
    if check.get("status") not in (None, "COMPLETED"):
        return "running"
    result = check.get("conclusion") or check.get("state")
    if result in ("PENDING", "EXPECTED"):
        return "running"
    if result == "SUCCESS":
        return "done"
    return "skipped" if result in ("SKIPPED", "NEUTRAL") else "failed"


def check_state(rollup, reviewer):
    """Worst state among the latest run of every check the reviewer owns."""
    if not reviewer["check"]:
        return None
    latest = {}
    for check in rollup:
        name = check.get("name") or check.get("context") or ""
        if not reviewer["check"].fullmatch(name):
            continue
        state = run_state(check)
        started = check.get("startedAt") or ""
        # A queued run has no start time yet, so it is newer than any started one.
        order = (state == "running" and started in NOT_STARTED, started)
        if name not in latest or order > latest[name][0]:
            latest[name] = (order, state)
    states = {state for _, state in latest.values()}
    return next((s for s in ("failed", "running", "skipped", "done") if s in states), None)


def signal(pr, reviewer):
    """One of done, running, skipped, failed, or None when the reviewer said nothing."""
    check = check_state(pr["statusCheckRollup"], reviewer)
    bodies = [c.get("body") or "" for c in pr["comments"] if written_by(c, reviewer)]
    reviewed = any(written_by(r, reviewer) and r.get("state") != "PENDING" for r in pr["reviews"])

    def noticed(key):
        return bool(reviewer[key]) and any(reviewer[key].search(body) for body in bodies)

    if check in ("failed", "running"):
        return check
    if reviewer["done"] == "review" and reviewed:
        return "done"
    # A check can succeed without a review having happened, so the notice wins.
    if noticed("skip_notice"):
        return "skipped"
    if noticed("in_progress_notice"):
        return "running"
    if reviewer["done"] == "check" and check == "done":
        return "done"
    return "skipped" if check == "skipped" else None


def findings(pr, reviewer):
    """Blocking and minor threads opened since the last commit."""
    since = parse_time(pr["lastCommitAt"])
    blocking, minor = [], 0
    for thread in pr["reviewThreads"]:
        first = (thread.get("comments") or {}).get("nodes") or []
        if not first or not written_by(first[0], reviewer) or parse_time(first[0]["createdAt"]) < since:
            continue
        body = first[0].get("body") or ""
        if any(p.search(body) for p in reviewer["blocking_severity"]):
            blocking.append(thread.get("path") or "")
        elif any(p.search(body) for p in reviewer["minor_severity"]):
            minor += 1
    return blocking, minor


def evaluate(pr, config, now=None):
    missing = [key for key in PR_KEYS if pr.get(key) is None]
    if missing:
        raise ValueError(f"pull request data is missing: {missing}")
    names = [r["name"] for r in config["reviewers"]]
    for name in names:
        if names.count(name) > 1:
            raise ValueError(f"duplicate reviewer name: {name}")
    now = now or datetime.now(timezone.utc)
    age = (now - parse_time(pr["createdAt"])).total_seconds() / 60
    posted = {(c.get("body") or "").strip() for c in pr["comments"]}
    states, held, request, minor = {}, [], [], 0
    for reviewer in config["reviewers"]:
        name = reviewer["name"]
        state = signal(pr, reviewer)
        if state is None:
            state = "waiting" if age < config["wait_minutes"] else "skipped"
            command = reviewer["request_comment"]
            if command and command.strip() not in posted:
                request.append(command)
        blocking, count = findings(pr, reviewer)
        minor += count
        if blocking or state == "failed":
            held.append(name)
        states[name] = state
    if held or pr.get("reviewDecision") == "CHANGES_REQUESTED":
        verdict = "held"
    elif "running" in states.values():
        verdict = "running"
    elif "waiting" in states.values():
        verdict = "waiting"
    elif config["review_required"] and "done" not in states.values():
        verdict = "missing"
    else:
        verdict = "pass"
    return {"verdict": verdict, "reviewers": states, "held_by": held, "minor": minor, "request": request}


def report(pr, config):
    """Print the result and return the exit code."""
    result = evaluate(pr, config)
    print(json.dumps(result))
    return 0 if result["verdict"] == "pass" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("pull_request", type=Path)
    parser.add_argument("--config", type=Path, default=CONFIG)
    args = parser.parse_args(argv)
    try:
        pr = json.loads(args.pull_request.read_text(encoding="utf-8-sig"))
        return report(pr, load_config(args.config))
    except INPUT_ERRORS as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
