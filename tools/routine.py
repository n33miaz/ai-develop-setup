"""Read-only routine check commands for headless agents (issue #895).

Each command answers one check in one call with capped output:
- threads <pr...>  : unresolved review threads as path:line [author] severity: title,
                     prefixed with repo#number when several PRs are given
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


GH_CMD = ["gh"]
FAILED_CONCLUSIONS = frozenset({
    "failure", "timed_out", "startup_failure", "action_required", "cancelled",
})
OPEN_PRS_JQ = ".[] | {number: .number, ref: .head.ref}"
SEVERITY_RE = re.compile(r"\b(critical|high|medium|low|nit|info|p[0-3])\b", re.IGNORECASE)
LEADING_COMMENTS_RE = re.compile(r"\A(?:\s*<!--.*?-->)+", re.DOTALL)
GRAPHQL_THREADS = (
    "query($owner:String!,$name:String!,$number:Int!,$endCursor:String){"
    "repository(owner:$owner,name:$name){pullRequest(number:$number){"
    "reviewThreads(first:50,after:$endCursor){pageInfo{hasNextPage endCursor} "
    "nodes{isResolved path line comments(first:1){nodes{author{login} body}}}}}}}"
)
THREADS_JQ = (
    ".data.repository.pullRequest.reviewThreads.nodes[] | select(.isResolved == false) | "
    "{path: .path, line: .line, author: .comments.nodes[0].author.login, title: .comments.nodes[0].body}"
)


def _run(cmd: list[str], env: dict | None = None, cwd: Path | None = None) -> subprocess.CompletedProcess:
    """Run a command decoding output as UTF-8 regardless of the Windows code page."""
    return subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                          env=env, cwd=cwd, check=False)


def run_git(path: Path, args: list[str]) -> subprocess.CompletedProcess:
    """Run a read-only git command that never takes optional locks or refreshes the index."""
    return _run(["git", "--no-optional-locks", "-C", str(path)] + args)


def run_gh(args: list[str], token: str | None = None, cwd: Path | None = None) -> subprocess.CompletedProcess:
    """Run a gh command with the token from the credential store."""
    env = os.environ.copy()
    if token:
        env["GH_TOKEN"] = token
    return _run(GH_CMD + args, env=env, cwd=cwd)


def get_gh_token() -> str:
    """Get the GitHub token from the host credential store."""
    result = run_gh(["auth", "token"])
    if result.returncode != 0:
        raise RuntimeError(f"gh auth token failed: {result.stderr.strip()}")
    return result.stdout.strip()


def cap_lines(text: str, line_cap: int, width_cap: int) -> str:
    """Cap output to at most line_cap lines of at most width_cap columns, markers included."""
    if not text:
        return ""
    line_cap = max(line_cap, 1)
    width_cap = max(width_cap, 2)
    lines = text.splitlines()
    if len(lines) > line_cap:
        hidden = len(lines) - (line_cap - 1)
        lines = lines[: line_cap - 1] + [f"... ({hidden} more lines)"]
    return "\n".join(line if len(line) <= width_cap else line[: width_cap - 1] + "…" for line in lines)


def positive_int(value: str) -> int:
    if not value.isdigit() or int(value) < 1:
        raise argparse.ArgumentTypeError(f"not a positive number: {value!r}")
    return int(value)


def pr_arg(value: str) -> tuple[str, int]:
    """Argparse type for a PR argument like '123' or 'owner/repo#123'."""
    try:
        return parse_pr_arg(value)
    except ValueError:
        raise argparse.ArgumentTypeError(f"not a PR reference: {value!r}")


def parse_pr_arg(arg: str) -> tuple[str, int]:
    """Parse PR argument like '123' or 'owner/repo#123'."""
    repo, sep, num = arg.partition("#")
    if not sep:
        repo, num = GITHUB_REPO, arg
    if not num.isdigit() or not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        raise ValueError(arg)
    return repo, int(num)


def parse_json_lines(text: str) -> list[dict]:
    """Parse one JSON object per line; raise RuntimeError instead of dropping a bad record."""
    records = []
    # Not splitlines(): gh leaves U+0085 and U+2028 unescaped inside JSON strings.
    for number, line in enumerate(text.split("\n"), 1):
        if not line.strip():
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            record = None
        if not isinstance(record, dict):
            raise RuntimeError(f"unreadable record in gh output (line {number})")
        records.append(record)
    return records


def comment_title(body: str) -> str:
    """First line of a review comment, after any leading HTML comments."""
    text = LEADING_COMMENTS_RE.sub("", body).strip()
    return text.splitlines()[0] if text else ""


def fetch_open_prs(token: str) -> tuple[list[tuple[int, str]], str | None]:
    """Return ([(number, head branch)], error) for all open PRs, paginated."""
    result = run_gh(["api", f"repos/{GITHUB_REPO}/pulls?state=open&per_page=100", "--paginate",
                     "--jq", OPEN_PRS_JQ], token=token)
    if result.returncode != 0:
        return [], result.stderr.strip() or "gh failed"
    try:
        return [(int(item["number"]), str(item["ref"])) for item in parse_json_lines(result.stdout)], None
    except RuntimeError as exc:
        return [], str(exc)
    except (KeyError, TypeError, ValueError):
        return [], "unreadable record in gh output (missing number or branch)"


def branch_issue_number(branch: str) -> int | None:
    """Issue number of a branch like fix/123-name or feature/#123, compared as a whole integer."""
    m = re.search(r"[/#](\d+)(?!\d)", branch)
    return int(m.group(1)) if m else None


def cmd_threads(argv: list[str]) -> int:
    """List unresolved review threads for one or more PRs."""
    parser = argparse.ArgumentParser(
        prog="routine threads",
        description="Unresolved review threads as path:line [author] severity: title",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("prs", nargs="+", type=pr_arg, help="PR numbers (e.g., 123) or owner/repo#123")
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()
    all_threads = []

    for repo, pr_num in args.prs:
        owner, name = repo.split("/", 1)
        result = run_gh([
            "api", "graphql", "--paginate",
            "-f", f"query={GRAPHQL_THREADS}",
            "-f", f"owner={owner}", "-f", f"name={name}", "-F", f"number={pr_num}",
            "--jq", THREADS_JQ,
        ], token=token)
        if result.returncode != 0:
            print(f"Error fetching threads for {repo}#{pr_num}: {result.stderr.strip()}", file=sys.stderr)
            return 1
        prefix = f"{repo}#{pr_num} " if len(args.prs) > 1 else ""
        for thread in parse_json_lines(result.stdout):
            title = comment_title(thread.get("title") or "")
            sev = SEVERITY_RE.search(title)
            severity = sev.group(1).upper() if sev else "NONE"
            all_threads.append(
                f"{prefix}{thread.get('path') or '?'}:{thread.get('line') or '?'} "
                f"[{thread.get('author') or '?'}] {severity}: {title}"
            )

    output = "\n".join(all_threads) if all_threads else "(no unresolved threads)"
    print(cap_lines(output, args.lines, args.width))
    return 0


BASE_REF = "origin/develop"
# GitHub names its own post-action steps "Post <step>"; the other words count only as the whole name.
CLEANUP_GROUP_RE = re.compile(r"^(?:Post \S.*|(?i:clean ?up|teardown))$")
RUN_URL_RE = re.compile(r"/actions/runs/(\d+)")


LOG_LINE_RE = re.compile(r"^(?:([^\t]*\t[^\t]*)\t)?\ufeff*(?:\d{4}-\d\d-\d\dT\S+ )?\ufeff*(.*)$", re.DOTALL)
ERROR_PAYLOAD_RE = re.compile(r"^(?:##\[error\]|::error(?: |::))")


def split_log_line(line: str) -> tuple[str | None, str]:
    """Split a CI log line into (job/step key or None, payload without BOM and timestamp)."""
    m = LOG_LINE_RE.match(line)
    return m.group(1), m.group(2)


def configure_output() -> None:
    """Make stdout/stderr UTF-8 and never raise on unencodable characters."""
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")


def is_error_line(line: str) -> bool:
    return bool(ERROR_PAYLOAD_RE.match(split_log_line(line)[1]))


def ahead_behind(path: Path) -> tuple[int, int] | None:
    """Return (ahead, behind) of HEAD vs the base ref, or None when the base ref is unavailable."""
    result = run_git(path, ["rev-list", "--left-right", "--count", f"{BASE_REF}...HEAD"])
    parts = result.stdout.split()
    if result.returncode != 0 or len(parts) != 2:
        return None
    return int(parts[1]), int(parts[0])


def parse_failed_log(log: str) -> tuple[list[str], list[str]]:
    """Parse a failed CI log to extract error lines and context before the first real error.

    Returns (context_lines, error_lines): up to 10 lines before the first error outside a
    cleanup/teardown/post group, and every error line outside such groups. Group state is
    tracked from the first line of the log.
    """
    lines = log.splitlines()
    real_errors = []
    groups: list[bool] = []
    last_key = None
    for i, line in enumerate(lines):
        key, payload = split_log_line(line)
        if key != last_key:
            groups = []
            last_key = key
        if payload.startswith("##[group]"):
            groups.append(bool(CLEANUP_GROUP_RE.search(payload[len("##[group]"):])))
            continue
        if payload.startswith("##[endgroup]"):
            if groups:
                groups.pop()
            continue
        step = key.split("\t", 1)[1] if key and "\t" in key else ""
        in_cleanup = any(groups) or bool(CLEANUP_GROUP_RE.search(step))
        if ERROR_PAYLOAD_RE.match(payload) and not in_cleanup:
            real_errors.append(i)
    if not real_errors:
        return [], []
    return lines[max(0, real_errors[0] - 10):real_errors[0]], [lines[i] for i in real_errors]


def cmd_ci(argv: list[str]) -> int:
    """Show failed CI checks, run ids, error lines and context."""
    parser = argparse.ArgumentParser(
        prog="routine ci",
        description="Failed CI checks, run ids, error lines and context before ##[error]",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("target", type=positive_int, help="PR number (e.g., 123), or a run ID with --run")
    parser.add_argument("--run", action="store_true", help="Treat target as a workflow run ID instead of a PR number")
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()
    repo = GITHUB_REPO
    exit_code = 0
    run_ids: list[str] = []

    if not args.run:
        head = run_gh(["api", f"repos/{repo}/pulls/{args.target}", "--jq", ".head.sha"], token=token)
        sha = head.stdout.strip()
        if head.returncode != 0 or not sha:
            print(f"Error fetching PR head: {head.stderr.strip()}", file=sys.stderr)
            return 1
        result = run_gh([
            "api", f"repos/{repo}/commits/{sha}/check-runs?per_page=100", "--paginate",
            "--jq", ".check_runs[] | {name: .name, id: .id, url: .details_url, "
                    "conclusion: .conclusion, started: .started_at}",
        ], token=token)
        if result.returncode != 0:
            print(f"Error fetching check runs: {result.stderr.strip()}", file=sys.stderr)
            return 1

        latest: dict[str, dict] = {}
        for check in parse_json_lines(result.stdout):
            # Check-run ids grow monotonically; started_at is null for runs that never started.
            prev = latest.get(check["name"])
            if prev is None or (check.get("id") or 0) > (prev.get("id") or 0):
                latest[check["name"]] = check

        failed_checks = []
        for check in latest.values():
            if check.get("conclusion") not in FAILED_CONCLUSIONS:
                continue
            failed_checks.append(f"{check['name']} (id: {check['id']})")
            m = RUN_URL_RE.search(check.get("url") or "")
            if m and m.group(1) not in run_ids:
                run_ids.append(m.group(1))

        output_lines = ["Failed checks:"]
        output_lines.extend(f"  {c}" for c in failed_checks) if failed_checks else output_lines.append("  (none)")
        output_lines.append("")
    else:
        run_ids = [str(args.target)]
        output_lines = [f"Run ID: {args.target}", ""]

    for run_id in run_ids:
        output_lines.append(f"Run {run_id} failed log:")
        log_result = run_gh(["run", "view", run_id, "--repo", repo, "--log-failed"], token=token)
        if log_result.returncode != 0:
            output_lines.append(f"  Error fetching log: {log_result.stderr.strip()}")
            exit_code = 1
            continue

        context, errors = parse_failed_log(log_result.stdout)
        if context:
            output_lines.append("  Context before first error:")
            output_lines.extend(f"    {line}" for line in context)
        if errors:
            output_lines.append("  Error lines:")
            output_lines.extend(f"    {line}" for line in errors)
        else:
            output_lines.append("  (no error lines found)")
        output_lines.append("")

    print(cap_lines("\n".join(output_lines).rstrip(), args.lines, args.width))
    return exit_code


def format_age(seconds: float) -> str:
    total = max(0, int(seconds))
    if total >= 86400:
        return f"{total // 86400}d ago"
    if total >= 3600:
        return f"{total // 3600}h ago"
    return f"{total // 60}m ago"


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

    result = _run(["git", "--no-optional-locks", "worktree", "list", "--porcelain"])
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

    exit_code = 0
    try:
        token = get_gh_token()
        prs, pr_error = fetch_open_prs(token)
    except (RuntimeError, OSError) as exc:
        prs, pr_error = [], str(exc)
    if pr_error:
        print(f"Error fetching open PRs: {pr_error}", file=sys.stderr)
        exit_code = 1
    pr_by_branch = {}
    for number, ref in prs:
        pr_by_branch.setdefault(ref, number)
    output_lines = []

    for wt in worktrees:
        path = wt.get("path", "?")
        branch = wt.get("branch", wt.get("head", "?")[:8] if wt.get("head") else "?")
        if branch.startswith("refs/heads/"):
            branch = branch[11:]

        if wt.get("bare"):
            output_lines.append(f"{path}  (bare)")
            continue
        wt_path = Path(path)
        dirty_result = run_git(wt_path, ["status", "--porcelain"])
        if dirty_result.returncode != 0:
            dirty_str = "status unavailable"
            exit_code = 1
        else:
            dirty_count = len(dirty_result.stdout.strip().splitlines())
            dirty_str = f"{dirty_count} dirty" if dirty_count else "clean"

        ab = ahead_behind(wt_path)
        if ab is None:
            ab_str = f"unknown ({BASE_REF} not found)"
        else:
            ahead, behind = ab
            ab_str = f"ahead {ahead}, behind {behind}" if ahead or behind else "even"

        log_result = run_git(wt_path, ["log", "-1", "--format=%ct %s"])
        age_str = "?"
        subject = ""
        if log_result.returncode == 0 and log_result.stdout.strip():
            ts_text, _, subject = log_result.stdout.strip("\r\n").partition(" ")
            if ts_text.isdigit():
                age = datetime.now(timezone.utc) - datetime.fromtimestamp(int(ts_text), timezone.utc)
                age_str = format_age(age.total_seconds())

        pr_num = pr_by_branch.get(branch, "?")
        output_lines.append(f"{path}  {branch}  {dirty_str}  {ab_str}  {age_str}  PR #{pr_num}  {subject[:60]}")

    output = "\n".join(output_lines) if output_lines else "(no worktrees)"
    print(cap_lines(output, args.lines, args.width))
    return exit_code


def cmd_issues(argv: list[str]) -> int:
    """List open issues, marked when an open PR branch already covers them."""
    parser = argparse.ArgumentParser(
        prog="routine issues",
        description="Open issues, marked when an open PR branch already covers them",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help=f"Max output lines (default: {DEFAULT_LINE_CAP})")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help=f"Max columns per line (default: {DEFAULT_WIDTH_CAP})")
    args = parser.parse_args(argv)

    token = get_gh_token()

    issues_result = run_gh([
        "api",
        f"repos/{GITHUB_REPO}/issues",
        "--paginate",
        "--jq", ".[] | select(.state == \"open\" and .pull_request == null) | {number: .number, title: .title, labels: [.labels[].name]}",
    ], token=token)
    if issues_result.returncode != 0:
        print(f"Error fetching issues: {issues_result.stderr.strip()}", file=sys.stderr)
        return 1

    issues = parse_json_lines(issues_result.stdout)

    prs, pr_error = fetch_open_prs(token)
    if pr_error:
        print(f"Error fetching open PRs: {pr_error}", file=sys.stderr)
        return 1
    covering: dict[int, str] = {}
    for _, branch in prs:
        num = branch_issue_number(branch)
        if num is not None:
            covering.setdefault(num, branch)

    output_lines = []
    for issue in issues:
        num = issue["number"]
        labels = ", ".join(issue.get("labels", []))
        marker = f" [PR branch: {covering[num]}]" if num in covering else ""
        title = " ".join(issue["title"].split())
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

    status_result = run_git(repo_path, ["status", "--short"])
    if status_result.returncode != 0:
        print(f"git status failed for {repo_path}: {status_result.stderr.strip()}", file=sys.stderr)
        return 1
    status_lines = status_result.stdout.strip().splitlines()
    dirty_count = len(status_lines)

    branch_result = run_git(repo_path, ["branch", "--show-current"])
    branch = branch_result.stdout.strip() if branch_result.returncode == 0 else ""
    if not branch:
        sha = run_git(repo_path, ["rev-parse", "--short", "HEAD"]).stdout.strip() or "?"
        branch = f"HEAD (detached at {sha})"

    base_result = run_git(repo_path, ["merge-base", BASE_REF, "HEAD"])
    merge_base = base_result.stdout.strip() if base_result.returncode == 0 else ""

    ab = ahead_behind(repo_path)

    log_result = run_git(repo_path, ["log", "-5", "--oneline"])
    commits = log_result.stdout.strip().splitlines() if log_result.returncode == 0 and log_result.stdout.strip() else []

    diff_stat = ""
    if merge_base:
        diff_result = run_git(repo_path, ["diff", "--stat", merge_base, "HEAD"])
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

    print(cap_lines("\n".join(output_lines), args.lines, args.width))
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
    configure_output()

    commands = {
        "threads": cmd_threads,
        "ci": cmd_ci,
        "lanes": cmd_lanes,
        "issues": cmd_issues,
        "orient": cmd_orient,
    }

    try:
        return commands[args.command](args.args)
    except (RuntimeError, OSError) as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())