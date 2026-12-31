"""Read-only routine check commands for headless agents (issue #895).

Each command answers one check in one call with capped output:
- threads <pr...>  : unresolved review threads as path:line [author] severity: title,
                     prefixed with repo#number when several PRs are given
- ci <pr|run>      : pending count, failed checks as workflow / name, pending or failed commit statuses,
                     runs that are pending or blocked without a check to show it, failed run ids, error lines and context before ##[error]
- lanes            : worktrees with branch, dirty files, ahead/behind, last commit age, open PR
- issues           : open issues, marked when an open PR branch covers them (not queued work)
- orient [path]    : branch, status, last commits, ahead/behind, diff --stat against merge base

All commands are read-only, take a line cap (default 40) and width cap (default 200) and,
where they apply, --repo and --base. Each error message on stderr obeys the same caps.
The GitHub token is read from the host credential store via `gh auth token` and never printed.

Exit code 0 on success, 1 on gh/API error, 2 on usage error.
"""

import argparse
import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


DEFAULT_LINE_CAP = 40
DEFAULT_WIDTH_CAP = 200
GITHUB_REPO = "n33miaz/ai-develop-setup"
BASE_REF = "origin/develop"

GH_CMD = ["gh"]
FAILED_CONCLUSIONS = frozenset({
    "failure", "timed_out", "startup_failure", "action_required", "cancelled",
})
OPEN_PRS_JQ = ".[] | {number: .number, ref: .head.ref, repo: .head.repo.full_name}"
# A severity counts only as a label: it starts the headline or a "|" or "·" segment and is closed by
# markup, punctuation or the segment end, so "low latency" in a title is not one.
SEVERITY_RE = re.compile(
    r"(?:^|[|·])[\W_]*(?:severity\W+)?"
    r"(?:(critical|high|medium|low|major|minor|trivial|nit|info)(?:\s+severity)?"
    r"(?=\s*(?:$|[|·:])|[\])*_]+(?!\w)|\s+[-–—]\s)|(p[0-3])\b)",
    re.IGNORECASE,
)
# SEVERITY_RE is quadratic on a run of separators, and anyone can write a review comment.
SEVERITY_SCAN_CHARS = 500
LABEL_LINE_END_RE = re.compile(r"[\s\])*_:]*(?:$|[|·])")
# Code spans are matched first so that a tag quoted in a title survives.
CODE_OR_TAG_RE = re.compile(r"(`[^`\n]*`)|</?(?:picture|source|img|sub|sup|br|span|strong|em|details|summary)\b[^<>]*>")
BOLD_LINE_RE = re.compile(r"^\*\*(.+)\*\*[ \t]*$", re.MULTILINE)
# Terminal sequences (CSI, then OSC and other strings, then short escapes), then lone control characters.
CONTROL_RE = re.compile(
    r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b[\]PX^_][^\x07\x1b\n]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]"
    r"|[\x00-\x08\x0b-\x1f\x7f-\x9f\u2028\u2029]"
)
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
    """Run a command decoding output as UTF-8, without newline translation (text mode turns a lone CR into LF)."""
    result = subprocess.run(cmd, capture_output=True, env=env, cwd=cwd, check=False)
    return subprocess.CompletedProcess(cmd, result.returncode, result.stdout.decode("utf-8", "replace"),
                                       result.stderr.decode("utf-8", "replace"))


def run_git(path: Path, args: list[str]) -> subprocess.CompletedProcess:
    """Run a read-only git command that never takes optional locks or refreshes the index."""
    return _run(["git", "--no-optional-locks", "-C", str(path)] + args)


def git_lines(text: str) -> list[str]:
    """Non-empty lines of git output; splitlines() would also break at a form feed or U+2028 in a subject or path."""
    return [line for line in text.split("\n") if line]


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
    """Cap output to at most line_cap lines of at most width_cap columns, markers included, without control characters."""
    if not text:
        return ""
    line_cap = max(line_cap, 1)
    width_cap = max(width_cap, 2)
    lines = CONTROL_RE.sub("", text.replace("\t", " ")).split("\n")
    if len(lines) > line_cap:
        hidden = len(lines) - (line_cap - 1)
        lines = lines[: line_cap - 1] + [f"... ({hidden} more lines)"]
    return "\n".join(line if len(line) <= width_cap else line[: width_cap - 1] + "…" for line in lines)


def print_error(message: str, line_cap: int = DEFAULT_LINE_CAP, width_cap: int = DEFAULT_WIDTH_CAP) -> None:
    """Print to stderr under the same caps: gh and git can answer with a whole error page."""
    print(cap_lines(message, line_cap, width_cap), file=sys.stderr)


def positive_int(value: str) -> int:
    if not re.fullmatch(r"[0-9]+", value) or int(value) < 1:
        raise argparse.ArgumentTypeError(f"not a positive number: {value!r}")
    return int(value)


def repo_arg(value: str) -> str:
    """Argparse type for owner/name."""
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", value):
        raise argparse.ArgumentTypeError(f"not owner/name: {value!r}")
    return value


def ref_arg(value: str) -> str:
    """Argparse type for a git ref; git would read a leading "-" as an option, and some options write files."""
    if not value or value.startswith("-"):
        raise argparse.ArgumentTypeError(f"not a git ref: {value!r}")
    return value


def parse_pr_arg(arg: str, default_repo: str = GITHUB_REPO) -> tuple[str, int]:
    """Parse PR argument like '123' or 'owner/repo#123'."""
    repo, sep, num = arg.partition("#")
    if not sep:
        repo, num = default_repo, arg
    return repo_arg(repo), positive_int(num)


def command_parser(name: str, description: str, repo: bool = False, base: bool = False) -> argparse.ArgumentParser:
    """Parser with the caps every command takes, plus --repo and --base for the commands that use them."""
    parser = argparse.ArgumentParser(prog=f"routine {name}", description=description)
    parser.add_argument("--lines", type=int, default=DEFAULT_LINE_CAP, help="Max output lines (default: %(default)s)")
    parser.add_argument("--width", type=int, default=DEFAULT_WIDTH_CAP, help="Max columns per line (default: %(default)s)")
    if repo:
        parser.add_argument("--repo", type=repo_arg, default=GITHUB_REPO, help="GitHub owner/name (default: %(default)s)")
    if base:
        parser.add_argument("--base", type=ref_arg, default=BASE_REF, help="Base branch ref (default: %(default)s)")
    return parser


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


def comment_headline(body: str) -> tuple[str, str]:
    """Return (severity or "NONE", title) of a review comment, ignoring leading HTML comments and tags.

    The title is the first line, or the next bold line when the first one only lists labels.
    """
    text = CODE_OR_TAG_RE.sub(lambda m: m.group(1) or "", LEADING_COMMENTS_RE.sub("", body)).strip()
    if not text:
        return "NONE", ""
    title = text.splitlines()[0]
    match = SEVERITY_RE.search(title[:SEVERITY_SCAN_CHARS])
    if not match:
        return "NONE", title
    if LABEL_LINE_END_RE.match(title, match.end()):
        bold = BOLD_LINE_RE.search(text, len(title))
        title = bold.group(1) if bold else title
    return (match.group(1) or match.group(2)).upper(), title


def fetch_open_prs(token: str, repo: str = GITHUB_REPO) -> tuple[list[tuple[int, str, str]], str | None]:
    """Return ([(number, head branch, head repository)], error) for all open PRs, paginated."""
    result = run_gh(["api", f"repos/{repo}/pulls?state=open&per_page=100", "--paginate",
                     "--jq", OPEN_PRS_JQ], token=token)
    if result.returncode != 0:
        return [], result.stderr.strip() or "gh failed"
    try:
        # The head repository is null when a fork was deleted.
        return [(int(item["number"]), str(item["ref"]), str(item.get("repo") or ""))
                for item in parse_json_lines(result.stdout)], None
    except RuntimeError as exc:
        return [], str(exc)
    except (KeyError, TypeError, ValueError):
        return [], "unreadable record in gh output (missing number or branch)"


def branch_issue_number(branch: str) -> int | None:
    """Issue number of a branch named as CONTRIBUTING.md documents, like fix/123-name."""
    m = re.match(r"(?:feature|fix|ci|docs)/([0-9]+)(?:-|\Z)", branch)
    return int(m.group(1)) if m else None


def cmd_threads(argv: list[str]) -> int:
    """List unresolved review threads for one or more PRs."""
    parser = command_parser("threads", "Unresolved review threads as path:line [author] severity: title", repo=True)
    parser.add_argument("prs", nargs="+", help="PR numbers (e.g., 123) or owner/repo#123")
    args = parser.parse_args(argv)
    try:
        prs = [parse_pr_arg(value, args.repo) for value in args.prs]
    except argparse.ArgumentTypeError as exc:
        parser.error(str(exc))

    token = get_gh_token()
    all_threads = []

    for repo, pr_num in prs:
        owner, name = repo.split("/", 1)
        result = run_gh([
            "api", "graphql", "--paginate",
            "-f", f"query={GRAPHQL_THREADS}",
            "-f", f"owner={owner}", "-f", f"name={name}", "-F", f"number={pr_num}",
            "--jq", THREADS_JQ,
        ], token=token)
        if result.returncode != 0:
            print_error(f"Error fetching threads for {repo}#{pr_num}: {result.stderr.strip()}", args.lines, args.width)
            return 1
        prefix = f"{repo}#{pr_num} " if len(prs) > 1 else ""
        for thread in parse_json_lines(result.stdout):
            severity, title = comment_headline(thread.get("title") or "")
            all_threads.append(
                f"{prefix}{thread.get('path') or '?'}:{thread.get('line') or '?'} "
                f"[{thread.get('author') or '?'}] {severity}: {title}"
            )

    output = "\n".join(all_threads) if all_threads else "(no unresolved threads)"
    print(cap_lines(output, args.lines, args.width))
    return 0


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


def ahead_behind(path: Path, base: str = BASE_REF) -> tuple[int, int] | None:
    """Return (ahead, behind) of HEAD vs the base ref, or None when the base ref is unavailable."""
    result = run_git(path, ["rev-list", "--left-right", "--count", f"{base}...HEAD"])
    parts = result.stdout.split()
    if result.returncode != 0 or len(parts) != 2:
        return None
    return int(parts[1]), int(parts[0])


def cleanup_keys(jobs: list[dict]) -> set[str]:
    """Log keys (job, tab, step) of the steps the runner adds: "Post " plus the name of an earlier step."""
    keys = set()
    for job in jobs:
        steps = job.get("steps") or []
        for i, step in enumerate(steps):
            if step.startswith("Post ") and step[len("Post "):] in steps[:i]:
                keys.add(f"{job['name']}\t{step}")
    return keys


def parse_failed_log(log: str, cleanup: set[str] = frozenset()) -> tuple[list[str], list[str]]:
    """Parse a failed CI log to extract error lines and context before the first real error.

    Returns (context_lines, error_lines): every error line outside the cleanup steps, and up to 10 lines
    before the first. A job that failed only in cleanup keeps its errors. A log group never hides an error.
    """
    lines = [line.removesuffix("\r") for line in log.split("\n")]
    errors = []
    for i, line in enumerate(lines):
        key, payload = split_log_line(line)
        if ERROR_PAYLOAD_RE.match(payload):
            errors.append((i, key, (key or "").split("\t")[0]))
    explained = {job for _, key, job in errors if key not in cleanup}
    real_errors = [i for i, key, job in errors if key not in cleanup or job not in explained]
    if not real_errors:
        return [], []
    return lines[max(0, real_errors[0] - 10):real_errors[0]], [lines[i] for i in real_errors]


def newest_runs(runs: list[dict]) -> dict[tuple, dict]:
    """Newest run of each workflow and event: a manual run does not replace a pull request run."""
    return {(run.get("workflow"), run.get("event")): run for run in sorted(runs, key=lambda run: run["id"])}


def current_checks(runs: dict[str, dict], checks: list[dict]) -> list[dict]:
    """Drop the checks of a run that a newer, unfinished run is replacing.

    The newer run creates its checks as its jobs start, so until then the old ones would count. A check
    created after the newer run's first one comes from a repeated older run and stays.
    """
    newest = newest_runs(list(runs.values()))
    first: dict[str, int] = {}
    for check in checks:
        first[check["run"]] = min(first.get(check["run"], check["id"]), check["id"])
    kept = []
    for check in checks:
        run = runs.get(check["run"])
        newer = newest[(run.get("workflow"), run.get("event"))] if run else None
        if newer and newer is not run and newer.get("conclusion") is None:
            start = first.get(str(newer["id"]))
            if start is None or check["id"] < start:
                continue
        kept.append(check)
    return kept


def unexplained_runs(runs: list[dict], checks: list[dict]) -> tuple[list[dict], list[dict]]:
    """Return (unfinished, blocked) newest runs whose state none of their own checks shows.

    A run waiting for approval, failed at startup or queued may have no check at all.
    """
    shown: dict[str, set] = {}
    for check in checks:
        shown.setdefault(check["run"], set()).add(check.get("conclusion"))
    unfinished, blocked = [], []
    for run in newest_runs(runs).values():
        conclusions = shown.get(str(run["id"]), set())
        if run.get("conclusion") is None:
            if None not in conclusions:
                unfinished.append(run)
        elif run["conclusion"] in FAILED_CONCLUSIONS and not conclusions & FAILED_CONCLUSIONS:
            blocked.append(run)
    return unfinished, blocked


def cmd_ci(argv: list[str]) -> int:
    """Show failed CI checks, run ids, error lines and context."""
    parser = command_parser("ci", "Failed CI checks, run ids, error lines and context before ##[error]", repo=True)
    parser.add_argument("target", type=positive_int, help="PR number (e.g., 123), or a run ID with --run")
    parser.add_argument("--run", action="store_true", help="Treat target as a workflow run ID instead of a PR number")
    args = parser.parse_args(argv)

    token = get_gh_token()
    repo = args.repo
    exit_code = 0
    run_ids: list[str] = []

    if not args.run:
        head = run_gh(["api", f"repos/{repo}/pulls/{args.target}", "--jq", ".head.sha"], token=token)
        sha = head.stdout.strip()
        if head.returncode != 0 or not sha:
            print_error(f"Error fetching PR head: {head.stderr.strip()}", args.lines, args.width)
            return 1
        result = run_gh([
            "api", f"repos/{repo}/commits/{sha}/check-runs?per_page=100", "--paginate",
            "--jq", ".check_runs[] | {name: .name, id: .id, url: .details_url, "
                    "app: .app.slug, conclusion: .conclusion}",
        ], token=token)
        # A check run does not carry its workflow; the run its URL points to does.
        runs_result = run_gh([
            "api", f"repos/{repo}/actions/runs?head_sha={sha}&per_page=100", "--paginate",
            "--jq", ".workflow_runs[] | {id: .id, workflow: .workflow_id, name: .name, "
                    "event: .event, status: .status, conclusion: .conclusion}",
        ], token=token)
        # Some results, such as those of external services, are published only as commit statuses.
        statuses_result = run_gh([
            "api", f"repos/{repo}/commits/{sha}/status?per_page=100", "--paginate",
            "--jq", ".statuses[] | {context: .context, state: .state}",
        ], token=token)
        for response in (result, runs_result, statuses_result):
            if response.returncode != 0:
                print_error(f"Error fetching check runs: {response.stderr.strip()}", args.lines, args.width)
                return 1

        runs = {str(run.get("id")): run for run in parse_json_lines(runs_result.stdout)}
        checks = parse_json_lines(result.stdout)
        latest: dict[tuple, dict] = {}
        for check in checks:
            m = RUN_URL_RE.search(check.get("url") or "")
            check["run"] = m.group(1) if m else None
        for check in current_checks(runs, checks):
            run = runs.get(check["run"], {})
            check["label"] = f"{run.get('name') or check.get('app') or '?'} / {check['name']}"
            # Check-run ids grow monotonically; started_at is null for runs that never started.
            key = (run.get("workflow") or check.get("app"), run.get("event"), check["name"])
            if key not in latest or (check.get("id") or 0) > (latest[key].get("id") or 0):
                latest[key] = check

        failed = [check for check in latest.values() if check.get("conclusion") in FAILED_CONCLUSIONS]
        run_ids = list(dict.fromkeys(check["run"] for check in failed if check["run"]))
        # Only the checks that are reported can explain a run.
        unfinished, blocked = unexplained_runs(list(runs.values()), list(latest.values()))
        statuses = parse_json_lines(statuses_result.stdout)
        waiting = [status for status in statuses if status.get("state") == "pending"]
        rejected = [status for status in statuses if status.get("state") in ("failure", "error")]
        pending = sum(check.get("conclusion") is None for check in latest.values()) + len(unfinished) + len(waiting)
        output_lines = [f"Pending checks: {pending}"]
        output_lines.extend(f"  {run.get('name') or '?'} (run: {run['id']}, {run.get('status') or '?'})"
                            for run in unfinished)
        output_lines.extend(f"  {status['context']} (status: pending)" for status in waiting)
        output_lines.append("Failed checks:")
        # A run without a failed check has no failed log to fetch.
        output_lines.extend([f"  {check['label']} (id: {check['id']})" for check in failed]
                            + [f"  {run.get('name') or '?'} (run: {run['id']}, {run['conclusion']})" for run in blocked]
                            + [f"  {status['context']} (status: {status['state']})" for status in rejected]
                            or ["  (none)"])
        output_lines.append("")
    else:
        run_ids = [str(args.target)]
        output_lines = [f"Run ID: {args.target}", ""]

    for run_id in run_ids:
        output_lines.append(f"Run {run_id} failed log:")
        log_result = run_gh(["run", "view", run_id, "--repo", repo, "--log-failed"], token=token)
        jobs_result = run_gh(["api", f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100", "--paginate",
                              "--jq", ".jobs[] | {name: .name, steps: [.steps[].name]}"], token=token)
        error = next((r.stderr.strip() for r in (log_result, jobs_result) if r.returncode != 0), None)
        if error is not None:
            output_lines.append(f"  Error fetching log: {error}")
            exit_code = 1
            continue

        context, errors = parse_failed_log(log_result.stdout, cleanup_keys(parse_json_lines(jobs_result.stdout)))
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


def parse_worktrees(porcelain: str) -> list[dict]:
    """Parse `git worktree list --porcelain` into one dict per worktree."""
    worktrees = []
    current = {}
    for line in porcelain.split("\n"):
        if not line:
            if current:
                worktrees.append(current)
                current = {}
            continue
        key, _, value = line.partition(" ")
        if key == "worktree":
            current["path"] = value
        elif key in ("HEAD", "branch"):
            current[key.lower()] = value
        elif key in ("detached", "bare", "prunable"):
            current[key] = True
    if current:
        worktrees.append(current)
    return worktrees


def cmd_lanes(argv: list[str]) -> int:
    """List worktrees with branch, dirty files, ahead/behind, last commit age, open PR."""
    parser = command_parser("lanes", "Worktrees with branch, dirty files, ahead/behind, last commit age, open PR", repo=True, base=True)
    args = parser.parse_args(argv)

    result = _run(["git", "--no-optional-locks", "worktree", "list", "--porcelain"])
    if result.returncode != 0:
        print_error(f"git worktree list failed: {result.stderr.strip()}", args.lines, args.width)
        return 1

    worktrees = parse_worktrees(result.stdout)

    exit_code = 0
    try:
        token = get_gh_token()
        prs, pr_error = fetch_open_prs(token, args.repo)
    except (RuntimeError, OSError) as exc:
        prs, pr_error = [], str(exc)
    if pr_error:
        print_error(f"Error fetching open PRs: {pr_error}", args.lines, args.width)
        exit_code = 1
    pr_by_branch = {}
    for number, ref, head_repo in prs:
        # A fork may use the same branch name as a local worktree.
        if head_repo.lower() == args.repo.lower():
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
            dirty_count = len(git_lines(dirty_result.stdout))
            dirty_str = f"{dirty_count} dirty" if dirty_count else "clean"

        ab = ahead_behind(wt_path, args.base)
        if ab is None:
            ab_str = f"unknown ({args.base} not found)"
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
    """List open issues, marked when an open PR branch covers them; queued work is not included."""
    parser = command_parser("issues", "Open issues, marked when an open PR branch covers them; queued work is not included", repo=True)
    args = parser.parse_args(argv)

    token = get_gh_token()

    issues_result = run_gh([
        "api",
        f"repos/{args.repo}/issues",
        "--paginate",
        "--jq", ".[] | select(.state == \"open\" and .pull_request == null) | {number: .number, title: .title, labels: [.labels[].name]}",
    ], token=token)
    if issues_result.returncode != 0:
        print_error(f"Error fetching issues: {issues_result.stderr.strip()}", args.lines, args.width)
        return 1

    issues = parse_json_lines(issues_result.stdout)

    prs, pr_error = fetch_open_prs(token, args.repo)
    if pr_error:
        print_error(f"Error fetching open PRs: {pr_error}", args.lines, args.width)
        return 1
    covering: dict[int, str] = {}
    for _, branch, _ in prs:
        num = branch_issue_number(branch)
        if num is not None:
            covering.setdefault(num, branch)

    # The product queue is readable only through the running daemon.
    output_lines = ["Open issues, marked by open PR branch (queued work is not included):"]
    for issue in issues:
        num = issue["number"]
        labels = ", ".join(issue.get("labels", []))
        # Before the title, so that the width cap cannot cut it.
        marker = f"[PR branch: {covering[num]}] " if num in covering else ""
        title = " ".join(issue["title"].split())
        output_lines.append(f"#{num} {marker}{title} ({labels})")

    if not issues:
        output_lines.append("(no open issues)")
    print(cap_lines("\n".join(output_lines), args.lines, args.width))
    return 0


def cmd_orient(argv: list[str]) -> int:
    """Show branch, status, last commits, ahead/behind, diff --stat against merge base."""
    parser = command_parser("orient", "Branch, status, last commits, ahead/behind, diff --stat against merge base", base=True)
    parser.add_argument("path", nargs="?", default=".", help="Path to git repository (default: current directory)")
    args = parser.parse_args(argv)

    repo_path = Path(args.path).resolve()

    status_result = run_git(repo_path, ["status", "--porcelain"])
    if status_result.returncode != 0:
        print_error(f"git status failed for {repo_path}: {status_result.stderr.strip()}", args.lines, args.width)
        return 1
    dirty_count = len(git_lines(status_result.stdout))
    exit_code = 0

    branch_result = run_git(repo_path, ["branch", "--show-current"])
    branch = branch_result.stdout.strip() if branch_result.returncode == 0 else ""
    if not branch:
        sha = run_git(repo_path, ["rev-parse", "--short", "HEAD"]).stdout.strip() or "?"
        branch = f"HEAD (detached at {sha})"

    base_result = run_git(repo_path, ["merge-base", args.base, "HEAD"])
    merge_base = base_result.stdout.strip() if base_result.returncode == 0 else ""

    ab = ahead_behind(repo_path, args.base)

    log_result = run_git(repo_path, ["log", "-5", "--oneline"])
    commits = git_lines(log_result.stdout) or ["(no commits)"]
    # git log also fails in a repository without commits, where HEAD does not resolve.
    if log_result.returncode != 0 and run_git(repo_path, ["rev-parse", "--verify", "--quiet", "HEAD"]).returncode == 0:
        print_error(f"git log failed: {log_result.stderr.strip()}", args.lines, args.width)
        commits = ["(unavailable)"]
        exit_code = 1

    diff_stat = []
    if merge_base:
        diff_result = run_git(repo_path, ["diff", "--stat", merge_base, "HEAD"])
        diff_stat = git_lines(diff_result.stdout)
        if diff_result.returncode != 0:
            print_error(f"git diff failed: {diff_result.stderr.strip()}", args.lines, args.width)
            diff_stat = ["(unavailable)"]
            exit_code = 1

    output_lines = [
        f"Repository: {repo_path}",
        f"Branch: {branch}",
        f"Status: {dirty_count} file(s) changed" if dirty_count else "Status: clean",
        (f"Ahead: {ab[0]}, Behind: {ab[1]}" if ab[0] or ab[1] else f"Ahead: 0, Behind: 0 (even with {args.base})")
        if ab else f"Ahead/Behind: unknown ({args.base} not found)",
        "",
        "Last 5 commits:",
    ]
    for commit in commits:
        output_lines.append(f"  {commit}")

    if diff_stat:
        output_lines.extend(["", f"Diff --stat vs merge-base ({args.base}):"])
        for line in diff_stat:
            output_lines.append(f"  {line}")
    else:
        output_lines.extend(["", f"Diff --stat vs merge-base ({args.base}): (no merge base or no changes)"])

    print(cap_lines("\n".join(output_lines), args.lines, args.width))
    return exit_code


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
        print_error(f"Error: {exc}")
        return 1


if __name__ == "__main__":
    sys.exit(main())