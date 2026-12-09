"""Read-only routine check commands for headless agents (issue #895).

Each command answers one check in one call with capped output:
- threads <pr...>  : unresolved review threads as path:line [author] severity: title
- ci <pr|run>      : failed checks, failed run ids, error lines and context before ##[error]
- lanes            : worktrees with branch, dirty files, ahead/behind, last commit age, open PR
- issues           : open issues, marked when an open PR branch or queued item already covers them
- orient [path]    : branch, status, last commits, ahead/behind, diff --stat against merge base

All commands are read-only, take a line cap (default 40) and width cap (default 200),
and read the GitHub token from the host credential store via `gh auth token` without printing it.

Exit code 0 on success, 1 on gh/API error, 2 on usage error.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import textwrap
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


DEFAULT_LINE_CAP = 40
DEFAULT_WIDTH_CAP = 200
GITHUB_REPO = "n33miaz/ai-develop-setup"


def run_gh(args: list[str], token: str | None = None, cwd: Path | None = None) -> subprocess.CompletedProcess:
    """Run a gh command with the token from the credential store."""
    env = os.environ.copy()
    if token:
        env["GH_TOKEN"] = token
    # Ensure gh uses the credential store for auth
    cmd = ["gh"] + args
    return subprocess.run(cmd, capture_output=True, text=True, env=env, cwd=cwd, check=False)


def get_gh_token() -> str:
    """Get the GitHub token from the host credential store."""
    result = run_gh(["auth", "token"])
    if result.returncode != 0:
        raise RuntimeError(f"gh auth token failed: {result.stderr.strip()}")
    return result.stdout.strip()


def cap_lines(text: str, line_cap: int, width_cap: int) -> str:
    """Cap output to line_cap lines and width_cap columns per line."""
    if not text:
        return ""
    lines = text.splitlines()
    if len(lines) > line_cap:
        lines = lines[:line_cap]
        lines.append(f"... ({len(text.splitlines()) - line_cap} more lines)")
    # Cap width per line
    capped = []
    for line in lines:
        if len(line) > width_cap:
            line = line[:width_cap] + "…"
        capped.append(line)
    return "\n".join(capped)


def parse_pr_arg(arg: str) -> tuple[str, int | None]:
    """Parse PR argument like '123' or 'owner/repo#123'."""
    if "#" in arg:
        repo_part, num_part = arg.split("#", 1)
        return repo_part, int(num_part)
    return GITHUB_REPO, int(arg)


def cmd_threads(argv: list[str]) -> int:
    """List unresolved review threads for one or more PRs."""
    parser = argparse.ArgumentParser(
        prog="routine threads",
        description="Unresolved review threads as path:line [author] severity: title",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("prs", nargs="+", help="PR numbers (e.g., 123) or owner/repo#123")
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()
    all_threads = []

    for pr_arg in args.prs:
        repo, pr_num = parse_pr_arg(pr_arg)
        # Get PR review threads with pagination
        page = 1
        while True:
            result = run_gh([
                "api",
                f"repos/{repo}/pulls/{pr_num}/review_threads",
                "--paginate",
                "--jq", ".[] | select(.is_resolved == false) | {path: .comments[0].path, line: .comments[0].line, author: .comments[0].user.login, severity: .comments[0].reaction_groups[0].content if .comments[0].reaction_groups else \"NONE\", title: .comments[0].body}",
            ], token=token)
            if result.returncode != 0:
                print(f"Error fetching threads for {repo}#{pr_num}: {result.stderr.strip()}", file=sys.stderr)
                return 1
            if not result.stdout.strip():
                break
            for line in result.stdout.strip().splitlines():
                try:
                    thread = json.loads(line)
                    path = thread.get("path", "?")
                    line_num = thread.get("line", "?")
                    author = thread.get("author", "?")
                    severity = thread.get("severity", "NONE")
                    title = thread.get("title", "").splitlines()[0] if thread.get("title") else ""
                    all_threads.append(f"{path}:{line_num} [{author}] {severity}: {title}")
                except json.JSONDecodeError:
                    continue
            break  # --paginate gets all pages

    output = "\n".join(all_threads) if all_threads else "(no unresolved threads)"
    print(cap_lines(output, args.lines, args.width))
    return 0


BASE_REF = "origin/develop"


def is_error_line(line: str) -> bool:
    return "##[error]" in line or "::error" in line


def ahead_behind(path: Path) -> tuple[int, int] | None:
    """Return (ahead, behind) of HEAD vs the base ref, or None when the base ref is unavailable."""
    result = subprocess.run(
        ["git", "-C", str(path), "rev-list", "--left-right", "--count", f"{BASE_REF}...HEAD"],
        capture_output=True, text=True, check=False
    )
    parts = result.stdout.split()
    if result.returncode != 0 or len(parts) != 2:
        return None
    return int(parts[1]), int(parts[0])


def parse_failed_log(log: str) -> tuple[list[str], list[str]]:
    """Parse a failed CI log to extract error lines and context before ##[error].

    Returns (context_lines, error_lines) where:
    - context_lines: up to 10 lines before the first ##[error]
    - error_lines: all lines containing ##[error], skipping cleanup/teardown/post groups
    """
    error_lines = []
    context_lines = []
    lines = log.splitlines()
    first_error_idx = -1

    # Find first error and collect context
    for i, line in enumerate(lines):
        if is_error_line(line):
            first_error_idx = i
            start = max(0, i - 10)
            context_lines = lines[start:i]
            break

    if first_error_idx == -1:
        return [], []

    # Collect all error lines, tracking group state to skip cleanup sections
    in_cleanup_group = False
    for line in lines[first_error_idx:]:
        # Check for group start/end
        if "##[group]" in line and ("cleanup" in line.lower() or "teardown" in line.lower() or "post" in line.lower()):
            in_cleanup_group = True
            continue
        if "##[endgroup]" in line:
            in_cleanup_group = False
            continue

        # Collect error lines outside cleanup groups
        if is_error_line(line) and not in_cleanup_group:
            error_lines.append(line)

    return context_lines, error_lines


def cmd_ci(argv: list[str]) -> int:
    """Show failed CI checks, run ids, error lines and context."""
    parser = argparse.ArgumentParser(
        prog="routine ci",
        description="Failed CI checks, run ids, error lines and context before ##[error]",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("target", help="PR number (e.g., 123), or a run ID with --run")
    parser.add_argument("--run", action="store_true", help="Treat target as a workflow run ID instead of a PR number")
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()
    target = args.target

    is_pr = not args.run
    if is_pr and not target.isdigit():
        print("Error: target must be a number", file=sys.stderr)
        return 1
    run_ids = []

    if is_pr:
        repo = GITHUB_REPO
        pr_num = int(target)
        # Get failed check runs for the PR
        result = run_gh([
            "api",
            f"repos/{repo}/pulls/{pr_num}/check-runs",
            "--jq", ".check_runs[] | select(.conclusion == \"failure\") | {name: .name, id: .id, url: .html_url}",
        ], token=token)
        if result.returncode != 0:
            print(f"Error fetching check runs: {result.stderr.strip()}", file=sys.stderr)
            return 1

        failed_checks = []
        for line in result.stdout.strip().splitlines():
            if line:
                try:
                    check = json.loads(line)
                    failed_checks.append(f"{check['name']} (id: {check['id']})")
                    # Get the run ID from the check run
                    run_result = run_gh([
                        "api",
                        f"repos/{repo}/check-runs/{check['id']}",
                        "--jq", ".check_suite.id",
                    ], token=token)
                    if run_result.returncode == 0 and run_result.stdout.strip():
                        run_ids.append(run_result.stdout.strip())
                except json.JSONDecodeError:
                    continue

        output_lines = ["Failed checks:"]
        output_lines.extend(f"  {c}" for c in failed_checks) if failed_checks else output_lines.append("  (none)")
        output_lines.append("")

    else:
        # Target is a run ID
        run_ids = [target]
        output_lines = [f"Run ID: {target}", ""]

    # For each run ID, get the failed log
    for run_id in run_ids:
        output_lines.append(f"Run {run_id} failed log:")
        log_result = run_gh(["run", "view", run_id, "--log-failed"], token=token)
        if log_result.returncode != 0:
            output_lines.append(f"  Error fetching log: {log_result.stderr.strip()}")
            continue

        context, errors = parse_failed_log(log_result.stdout)
        if context:
            output_lines.append("  Context before first error:")
            for line in context:
                output_lines.append(f"    {line}")
        if errors:
            output_lines.append("  Error lines:")
            for line in errors:
                output_lines.append(f"    {line}")
        else:
            output_lines.append("  (no error lines found)")
        output_lines.append("")

    output = "\n".join(output_lines).rstrip()
    print(cap_lines(output, args.lines, args.width))
    return 0


def cmd_lanes(argv: list[str]) -> int:
    """List worktrees with branch, dirty files, ahead/behind, last commit age, open PR."""
    parser = argparse.ArgumentParser(
        prog="routine lanes",
        description="Worktrees with branch, dirty files, ahead/behind, last commit age, open PR",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    # Get worktrees
    result = subprocess.run(
        ["git", "worktree", "list", "--porcelain"],
        capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        print(f"git worktree list failed: {result.stderr.strip()}", file=sys.stderr)
        return 1

    worktrees = []
    current = {}
    for line in result.stdout.splitlines():
        if not line:
            if current:
                worktrees.append(current)
                current = {}
            continue
        if line.startswith("worktree "):
            current["path"] = line[9:]
        elif line.startswith("HEAD "):
            current["head"] = line[5:]
        elif line.startswith("branch "):
            current["branch"] = line[7:]
        elif line == "detached":
            current["detached"] = True
        elif line == "bare":
            current["bare"] = True
    if current:
        worktrees.append(current)

    token = get_gh_token()
    output_lines = []

    for wt in worktrees:
        path = wt.get("path", "?")
        branch = wt.get("branch", wt.get("head", "?")[:8] if wt.get("head") else "?")
        if branch.startswith("refs/heads/"):
            branch = branch[11:]

        wt_path = Path(path)
        # Check for dirty files
        dirty_result = subprocess.run(
            ["git", "-C", str(wt_path), "status", "--porcelain"],
            capture_output=True, text=True, check=False
        )
        dirty_count = len(dirty_result.stdout.strip().splitlines()) if dirty_result.stdout.strip() else 0
        dirty_str = f"{dirty_count} dirty" if dirty_count else "clean"

        # Get ahead/behind vs base branch (develop)
        ab = ahead_behind(wt_path)
        if ab is None:
            ab_str = f"unknown ({BASE_REF} not found)"
        else:
            ahead, behind = ab
            ab_str = f"ahead {ahead}, behind {behind}" if ahead or behind else "even"

        # Last commit age
        log_result = subprocess.run(
            ["git", "-C", str(wt_path), "log", "-1", "--format=%ct %s"],
            capture_output=True, text=True, check=False
        )
        age_str = "?"
        subject = ""
        if log_result.returncode == 0 and log_result.stdout.strip():
            parts = log_result.stdout.strip().split(" ", 1)
            if len(parts) == 2:
                ts = int(parts[0])
                subject = parts[1]
                age = datetime.now(timezone.utc) - datetime.fromtimestamp(ts, timezone.utc)
                if age.days > 0:
                    age_str = f"{age.days}d ago"
                elif age.seconds > 3600:
                    age_str = f"{age.seconds // 3600}h ago"
                else:
                    age_str = f"{age.seconds // 60}m ago"

        # Find open PR for this branch
        pr_num = "?"
        if not branch.startswith("(") and branch != "?":
            pr_result = run_gh([
                "api",
                f"repos/{GITHUB_REPO}/pulls",
                "--jq", f".[] | select(.head.ref == \"{branch}\") | .number",
            ], token=token)
            if pr_result.returncode == 0 and pr_result.stdout.strip():
                pr_num = pr_result.stdout.strip().splitlines()[0]

        output_lines.append(f"{path}  {branch}  {dirty_str}  {ab_str}  {age_str}  PR #{pr_num}  {subject[:60]}")

    output = "\n".join(output_lines) if output_lines else "(no worktrees)"
    print(cap_lines(output, args.lines, args.width))
    return 0


def cmd_issues(argv: list[str]) -> int:
    """List open issues, marked when an open PR branch or queued item already covers them."""
    parser = argparse.ArgumentParser(
        prog="routine issues",
        description="Open issues, marked when an open PR branch or queued item already covers them",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()

    # Get open issues
    issues_result = run_gh([
        "api",
        f"repos/{GITHUB_REPO}/issues",
        "--paginate",
        "--jq", ".[] | select(.state == \"open\" and .pull_request == null) | {number: .number, title: .title, labels: [.labels[].name]}",
    ], token=token)
    if issues_result.returncode != 0:
        print(f"Error fetching issues: {issues_result.stderr.strip()}", file=sys.stderr)
        return 1

    issues = []
    for line in issues_result.stdout.strip().splitlines():
        if line:
            try:
                issues.append(json.loads(line))
            except json.JSONDecodeError:
                continue

    # Get open PR branches
    prs_result = run_gh([
        "api",
        f"repos/{GITHUB_REPO}/pulls",
        "--paginate",
        "--jq", ".[] | select(.state == \"open\") | .head.ref",
    ], token=token)
    pr_branches = set()
    if prs_result.returncode == 0:
        for line in prs_result.stdout.strip().splitlines():
            if line:
                pr_branches.add(line.strip())

    # Check for queued items (look for branch names in a queue file or similar)
    # For now, we'll just check if issue number appears in branch names
    queued = set()
    for branch in pr_branches:
        # Look for issue references like #123, fix/123, etc.
        m = re.search(r"[/#](\d+)", branch)
        if m:
            queued.add(int(m.group(1)))

    output_lines = []
    for issue in issues:
        num = issue["number"]
        title = issue["title"]
        labels = ", ".join(issue.get("labels", []))
        covered = []
        if num in queued:
            covered.append("queued")
        # Check if any PR branch references this issue
        for branch in pr_branches:
            if f"#{num}" in branch or f"/{num}" in branch or f"-{num}-" in branch:
                covered.append(f"PR branch: {branch}")
                break
        marker = f" [{', '.join(covered)}]" if covered else ""
        output_lines.append(f"#{num} {title} ({labels}){marker}")

    output = "\n".join(output_lines) if output_lines else "(no open issues)"
    print(cap_lines(output, args.lines, args.width))
    return 0


def cmd_orient(argv: list[str]) -> int:
    """Show branch, status, last commits, ahead/behind, diff --stat against merge base."""
    parser = argparse.ArgumentParser(
        prog="routine orient",
        description="Branch, status, last commits, ahead/behind, diff --stat against merge base",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("path", nargs="?", default=".", help="Path to git repository (default: current directory)")
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    repo_path = Path(args.path).resolve()

    # Get current branch
    branch_result = subprocess.run(
        ["git", "-C", str(repo_path), "branch", "--show-current"],
        capture_output=True, text=True, check=False
    )
    branch = branch_result.stdout.strip() if branch_result.returncode == 0 else "?"

    # Get status
    status_result = subprocess.run(
        ["git", "-C", str(repo_path), "status", "--short"],
        capture_output=True, text=True, check=False
    )
    status_lines = status_result.stdout.strip().splitlines() if status_result.stdout.strip() else []
    dirty_count = len(status_lines)

    # Get merge base with origin/develop
    base_result = subprocess.run(
        ["git", "-C", str(repo_path), "merge-base", "origin/develop", "HEAD"],
        capture_output=True, text=True, check=False
    )
    merge_base = base_result.stdout.strip() if base_result.returncode == 0 else ""

    # Get ahead/behind
    ab = ahead_behind(repo_path)

    # Last 5 commits
    log_result = subprocess.run(
        ["git", "-C", str(repo_path), "log", "-5", "--oneline"],
        capture_output=True, text=True, check=False
    )
    commits = log_result.stdout.strip().splitlines() if log_result.returncode == 0 and log_result.stdout.strip() else []

    # Diff --stat against merge base
    diff_stat = ""
    if merge_base:
        diff_result = subprocess.run(
            ["git", "-C", str(repo_path), "diff", "--stat", merge_base, "HEAD"],
            capture_output=True, text=True, check=False
        )
        if diff_result.returncode == 0:
            diff_stat = diff_result.stdout.strip()

    output_lines = [
        f"Repository: {repo_path}",
        f"Branch: {branch}",
        f"Status: {dirty_count} file(s) changed" if dirty_count else "Status: clean",
        (f"Ahead: {ab[0]}, Behind: {ab[1]}" if ab[0] or ab[1] else "Ahead: 0, Behind: 0 (even with origin/develop)")
        if ab else "Ahead/Behind: unknown (origin/develop not found)",
        "",
        "Last 5 commits:",
    ]
    for commit in commits:
        output_lines.append(f"  {commit}")

    if diff_stat:
        output_lines.extend(["", "Diff --stat vs merge-base (origin/develop):"])
        for line in diff_stat.splitlines():
            output_lines.append(f"  {line}")
    else:
        output_lines.extend(["", "Diff --stat vs merge-base (origin/develop): (no merge base or no changes)"])

    output = "\n".join(output_lines)
    print(cap_lines(output, args.lines, args.width))
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="routine",
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("command", choices=["threads", "ci", "lanes", "issues", "orient"])
    parser.add_argument("args", nargs=argparse.REMAINDER, help="Command arguments")
    args = parser.parse_args(argv)

    commands = {
        "threads": cmd_threads,
        "ci": cmd_ci,
        "lanes": cmd_lanes,
        "issues": cmd_issues,
        "orient": cmd_orient,
    }

    return commands[args.command](args.args)


if __name__ == "__main__":
    sys.exit(main())