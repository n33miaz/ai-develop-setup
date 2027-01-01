"""Answer whether a piece of work is new, already done, in progress or half ready (issue #1368).

    python tools/prior_work.py check --subject TEXT [--issue N] [--branch B] [--area GLOB]...
        [--repo owner/name] [--queue FILE] [--records FILE] [--reports DIR] [--json]

Read only: no file, index, ref or remote is written, and no model is called. Remote branches are
read as last fetched. Run it inside the repository being checked.

Verdict, first match wins: in_progress, half_ready, already_done, new. A match is the issue number
(a closing or referring pull request, or a branch named N-... or type/N-...), the branch given by
--branch, or the same words as the subject. A partial word overlap or a shared area is only listed
as related. A merged pull request finishes the work only if it closes the issue, or if it has the
same title and touches an --area.

--queue and --records each read a JSON array of objects with the optional text fields "subject",
"branch", "state" and "note" and the optional number "issue". A queue item counts while its state is
one of match.live_states; records are history and are only listed.

Exit code: 0 new, 2 incomplete or error, 10 already done, 11 in progress, 12 half ready.
Parameters: defaults/prior-work.toml.
"""

import argparse
import fnmatch
import json
import re
import sys
import tomllib
import unicodedata
from collections.abc import Callable
from datetime import datetime, timedelta, timezone
from pathlib import Path

import routine

CONFIG = Path(__file__).resolve().parent.parent / "defaults" / "prior-work.toml"
EXIT_CODES = {"new": 0, "new (incomplete)": 2, "already_done": 10, "in_progress": 11, "half_ready": 12}
# Order of the evidence lines, and precedence of the verdicts.
LEVELS = ("in_progress", "half_ready", "already_done", "related")
PR_FIELDS = ("number,title,body,url,headRefName,headRefOid,baseRefName,isCrossRepository,"
             "files,closingIssuesReferences")
PR_SEARCHES = {"open": None, "merged": "merged:>={}", "closed": "is:unmerged closed:>={}"}
REPORT_SUFFIXES = (".md", ".html")
HEADING_RE = re.compile(r"^#{1,6}[ \t]+(.+)$|<(?:title|h[1-6])\b[^>]*>([^<]+)", re.MULTILINE | re.IGNORECASE)
COMMIT_PREFIX_RE = re.compile(r"\A[a-z]+(?:\([^)]*\))?!?:\s*")
DATE_RE = re.compile(r"(?:19|20)\d\d[-_](?:0[1-9]|1[0-2])(?:[-_](?:0[1-9]|[12]\d|3[01]))?(?![0-9])")
QUOTED_RE = re.compile(r"<!--.*?-->|```.*?```|`[^`\n]*`", re.DOTALL)


def load_params(path: Path = CONFIG) -> dict:
    with open(path, "rb") as handle:
        return tomllib.load(handle)


def words(text: str, params: dict) -> frozenset[str]:
    """Comparable words of a title: no commit prefix, accents, case or stop words."""
    plain = unicodedata.normalize("NFKD", text.strip().lower()).encode("ascii", "ignore").decode()
    found = re.findall(r"[a-z0-9]+", COMMIT_PREFIX_RE.sub("", plain))
    return frozenset(found) - frozenset(params["match"]["stop_words"])


def branch_words(branch: str, params: dict) -> frozenset[str]:
    return words(re.sub(r"\A[0-9]+[-_]", "", branch.rsplit("/", 1)[-1]), params)


def branch_names_issue(branch: str, issue: int) -> bool:
    """True for N-... or type/N-...; a date, a version or a longer number does not name issue N."""
    return any(re.match(rf"{issue}(?:[-_]|\Z)", part) and not DATE_RE.match(part) for part in branch.split("/"))


def body_names_issue(body: str, keywords: str, issue: int, repo: str) -> bool:
    pattern = rf"\b(?:{keywords})\b:?\s+(?:{re.escape(repo)})?#{issue}\b"
    return re.search(pattern, QUOTED_RE.sub("", body), re.IGNORECASE) is not None


def in_areas(files: list[str], areas: list[str]) -> list[str]:
    return [name for name in files
            if any(fnmatch.fnmatchcase(name, area) or name.startswith(area.rstrip("/") + "/") for area in areas)]


def match_reasons(query: dict, params: dict, *, branch: str = "", title: frozenset = frozenset(),
                  issue: int | None = None) -> tuple[list[str], bool]:
    """Return (strong reasons, related by partial word overlap) for one candidate."""
    reasons = []
    number = query["issue"]
    if number is not None and (issue == number or (branch and branch_names_issue(branch, number))):
        reasons.append("issue")
    if branch and branch == query["branch"]:
        reasons.append("branch")
    subject = words(query["subject"], params)
    # One shared word is too little to say two pieces of work are the same.
    if len(subject) > 1 and subject in (title, branch_words(branch, params)):
        reasons.append("subject")
    candidate = title | branch_words(branch, params)
    shared = len(subject & candidate)
    related = shared >= min(2, len(subject)) and shared > 0 and shared / len(subject) >= params["match"]["token_overlap"]
    return reasons, related


def judge(query: dict, facts: dict, params: dict) -> dict:
    """Verdict and evidence from collected facts. Pure: reads nothing."""
    evidence: list[tuple[str, str]] = []
    refused = False
    number, areas, repo = query["issue"], query["areas"], query["repo"]
    base_name = params["git"]["base"].split("/", 1)[-1]

    def note(level: str | None, text: str, reasons: list[str], related: bool = False) -> None:
        if level and reasons:
            evidence.append((level, f"{text} [match: {', '.join(reasons)}]"))
        elif reasons or related:
            evidence.append(("related", f"{text} [match: {', '.join(reasons) or 'words'}]"))

    for source in ("queue", "records"):
        for item in facts.get(source, []):
            reasons, related = match_reasons(query, params, branch=item.get("branch") or "",
                                             title=words(item.get("subject") or "", params), issue=item.get("issue"))
            live = source == "queue" and item.get("state") in params["match"]["live_states"]
            text = " | ".join(str(item[key]) for key in ("subject", "branch", "state", "note") if item.get(key))
            note("in_progress" if live else None, f"{source} item: {text}", reasons, related)

    for name, headings in facts.get("reports", []):
        texts = [Path(name).stem, *headings]
        if any(match_reasons(query, params, title=words(text, params))[1] for text in texts):
            note(None, f"report: {name}", [], True)

    issue = facts.get("issue")
    reopened = bool(issue) and issue["state"] == "OPEN" and issue.get("stateReason") == "REOPENED"
    if issue and issue["state"] == "CLOSED":
        reason = issue.get("stateReason") or "COMPLETED"
        refused = reason in ("NOT_PLANNED", "DUPLICATE")
        closed_as = reason.lower().replace("_", " ")
        evidence.append(("already_done", f"issue #{number} closed as {closed_as}: {issue['title']} {issue['url']}"))
    elif issue:
        evidence.append(("related", f"issue #{number} is {issue['state'].lower()}: {issue['title']} {issue['url']}"))

    prs = facts.get("prs", [])
    merged_branches = {pr["headRefName"] for pr in prs if pr["state"] == "merged" and not pr["isCrossRepository"]}
    merged_tips = {pr["headRefOid"] for pr in prs if pr["state"] == "merged"}
    open_branches = {pr["headRefName"] for pr in prs if pr["state"] == "open" and not pr["isCrossRepository"]}
    for pr in prs:
        branch, state = pr["headRefName"], pr["state"]
        reasons, related = match_reasons(query, params, branch=branch, title=words(pr["title"], params))
        closes = number is not None and (
            body_names_issue(pr["body"] or "", "close[sd]?|fix(?:es|ed)?|resolve[sd]?", number, repo)
            or any(ref["number"] == number and ref["url"].lower().endswith(f"/{repo}/issues/{number}".lower())
                   for ref in pr["closingIssuesReferences"]))
        if closes:
            reasons = ["closes", *reasons]
        elif number is not None and body_names_issue(pr["body"] or "", "refs?|part of", number, repo):
            reasons = ["refers", *reasons]
        text = f"PR #{pr['number']} {state}: {pr['title']} {pr['url']}"
        touched = in_areas([item["path"] for item in pr["files"]], areas)
        if touched:
            text += f" ({len(touched)} files in area)"
        related = related or bool(touched and state == "open")
        level = None
        if state == "open":
            level = "in_progress"
        elif state == "closed" and branch not in merged_branches:
            level = "half_ready"
        elif state == "merged" and pr["baseRefName"] == base_name:
            same_title = words(pr["title"], params) == words(query["subject"], params)
            if (closes and not reopened) or (same_title and "subject" in reasons and touched):
                level = "already_done"
        note(level, text, reasons, related)

    in_worktree = set()
    for tree in facts.get("worktrees", []):
        branch = tree["branch"]
        in_worktree.add(branch)
        reasons, related = match_reasons(query, params, branch=branch)
        unpushed = 0 if tree["head"] in merged_tips else tree["unpushed"]
        touched = in_areas(tree["files"], areas)
        if not (tree["files"] or unpushed):
            continue
        text = (f"worktree {tree['path']} on {branch or 'detached HEAD'}: "
                f"{len(tree['files'])} uncommitted files, {unpushed} unpushed commits")
        note("half_ready", text, reasons, related or bool(touched))

    for branch, tip in facts.get("branches", []):
        if branch in open_branches or tip in merged_tips:
            continue
        reasons, related = match_reasons(query, params, branch=branch)
        where = " (checked out in a worktree)" if branch in in_worktree else ""
        note("half_ready", f"unmerged branch {branch} without open PR{where}", reasons, related)

    evidence.sort(key=lambda entry: LEVELS.index(entry[0]))
    unknown = facts.get("unknown", [])
    verdict = evidence[0][0] if evidence and evidence[0][0] != "related" else "new"
    if verdict == "new" and unknown:
        verdict = "new (incomplete)"
    return {"verdict": verdict, "exit": EXIT_CODES[verdict], "refused": refused,
            "evidence": [{"level": level, "text": text} for level, text in evidence],
            "unknown": [{"source": source, "reason": reason} for source, reason in unknown]}


def checked(result, what: str) -> str:
    if result.returncode != 0:
        raise RuntimeError(f"{what} failed: {result.stderr.strip()}")
    return result.stdout


def read_items(path: str) -> list[dict]:
    data = json.loads(Path(path).read_text(encoding="utf-8-sig"))
    if not isinstance(data, list) or not all(isinstance(item, dict) for item in data):
        raise ValueError("expected a JSON array of objects")
    for item in data:
        if not all(isinstance(item.get(key), (str, type(None))) for key in ("subject", "branch", "state", "note")):
            raise ValueError("subject, branch, state and note must be text")
        if not isinstance(item.get("issue"), (int, type(None))):
            raise ValueError("issue must be a number")
    return data


def read_reports(folder: str, params: dict) -> list[tuple[str, list[str]]]:
    root = Path(folder)
    if not root.is_dir():
        raise RuntimeError(f"not a folder: {folder}")
    paths = sorted(p for p in root.rglob("*") if p.suffix.lower() in REPORT_SUFFIXES and p.is_file())
    if len(paths) > params["limits"]["report_files"]:
        raise RuntimeError(f"more than {params['limits']['report_files']} report files")
    reports = []
    for path in paths:
        with open(path, "rb") as handle:
            text = handle.read(params["limits"]["report_bytes"]).decode("utf-8", "replace")
        reports.append((str(path), [(a or b).strip() for a, b in HEADING_RE.findall(text)]))
    return reports


def read_worktrees(root: Path, excluded: Callable[[Path], list[str]] | None = None) -> list[dict]:
    """State of every worktree; "excluded" returns the pathspecs git status must not look at in one."""
    listing = checked(routine.run_git(root, ["worktree", "list", "--porcelain"]), "git worktree list")
    trees = []
    for tree in routine.parse_worktrees(listing):
        if tree.get("bare") or tree.get("prunable"):
            continue
        path = Path(tree["path"])
        # On the command line: a submodule's "ignore" setting overrides the configured default.
        specs = ["--ignore-submodules=all", "--", ".", *excluded(path)] if excluded else []
        status = checked(routine.run_git(path, ["status", "--porcelain", "-z", "--untracked-files=all", *specs]),
                         f"git status in {path}")
        files, entries = [], iter(status.split("\0"))
        for entry in entries:
            if entry:
                files.append(entry[3:])
                if "R" in entry[:2] or "C" in entry[:2]:
                    next(entries, None)  # the original path of a rename or copy
        count = checked(routine.run_git(path, ["rev-list", "--count", "HEAD", "--not", "--remotes"]),
                        f"git rev-list in {path}")
        trees.append({"path": str(path), "branch": tree.get("branch", "").removeprefix("refs/heads/"),
                      "head": tree.get("head", ""), "files": files, "unpushed": int(count)})
    return trees


def read_branches(root: Path, base: str) -> list[tuple[str, str]]:
    output = checked(routine.run_git(root, ["for-each-ref", f"--no-merged={base}",
                                            "--format=%(refname) %(objectname)", "refs/heads", "refs/remotes"]),
                     "git for-each-ref")
    branches = {}
    for line in routine.git_lines(output):
        ref, tip = line.split()
        # refs/heads/<name> or refs/remotes/<remote>/<name>; a local tip is listed first and wins.
        name = ref.split("/", 2 if ref.startswith("refs/heads/") else 3)[-1]
        branches.setdefault(name, tip)
    return list(branches.items())


def gh_json(args: list[str], token: str):
    return json.loads(checked(routine.run_gh(args, token=token), f"gh {args[0]} {args[1]}"))


def read_prs(token: str, repo: str, params: dict) -> list[dict]:
    since = (datetime.now(timezone.utc) - timedelta(days=params["window"]["merged_days"])).date().isoformat()
    limit = params["limits"]["pull_requests"]
    prs = []
    for state, search in PR_SEARCHES.items():
        args = ["pr", "list", "--repo", repo, "--state", state, "--limit", str(limit), "--json", PR_FIELDS]
        if search:
            args += ["--search", search.format(since)]
        found = gh_json(args, token)
        if len(found) >= limit:
            raise RuntimeError(f"{state} pull requests reached the limit of {limit}")
        prs += [{**pr, "state": state} for pr in found]
    return prs


def collect(query: dict, params: dict, root: Path, queue: str | None = None, records: str | None = None,
            reports: str | None = None) -> dict:
    """Read every source that is on; a failure is recorded under "unknown", never dropped."""
    facts: dict = {"unknown": []}

    def read(source: str, key: str, reader) -> None:
        if not params["sources"][source]:
            return
        try:
            facts[key] = reader()
        except (OSError, RuntimeError, ValueError) as exc:
            facts["unknown"].append((source, " ".join(str(exc).split()) or type(exc).__name__))

    if queue:
        read("queue", "queue", lambda: read_items(queue))
    if records:
        read("records", "records", lambda: read_items(records))
    if reports:
        read("reports", "reports", lambda: read_reports(reports, params))
    read("worktrees", "worktrees", lambda: read_worktrees(root))
    read("branches", "branches", lambda: read_branches(root, params["git"]["base"]))
    repo, number = query["repo"], query["issue"]
    if number is not None:
        read("issue", "issue", lambda: gh_json(
            ["issue", "view", str(number), "--repo", repo, "--json", "state,stateReason,title,url"],
            routine.get_gh_token()))
    read("pull_requests", "prs", lambda: read_prs(routine.get_gh_token(), repo, params))
    return facts


def render(result: dict, params: dict) -> str:
    cap, width = params["limits"]["evidence_lines"], params["limits"]["width"]

    def line(text: str) -> str:
        return "  " + routine.cap_lines(" ".join(text.split()), 1, width - 2)

    lines = [f"verdict: {result['verdict']}" + (" (refused)" if result["refused"] else "")]
    lines += [line(f"{entry['level']}: {entry['text']}") for entry in result["evidence"][:cap]]
    if len(result["evidence"]) > cap:
        lines.append(f"  ... ({len(result['evidence']) - cap} more)")
    lines += [line(f"unknown: {entry['source']}: {entry['reason']}") for entry in result["unknown"]]
    return "\n".join(lines)


def main(argv: list[str] | None = None, root: Path | None = None) -> int:
    parser = argparse.ArgumentParser(prog="prior_work", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["check"])
    parser.add_argument("--subject", required=True, help="What the work is, as a title")
    parser.add_argument("--issue", type=routine.positive_int, help="Issue number of the work")
    parser.add_argument("--branch", type=routine.ref_arg, help="Branch planned or used for the work")
    parser.add_argument("--area", action="append", default=[], help="Path glob or folder the work touches; repeatable")
    parser.add_argument("--repo", type=routine.repo_arg, default=routine.GITHUB_REPO,
                        help="GitHub owner/name (default: %(default)s)")
    parser.add_argument("--queue", help="JSON file with queued and live items")
    parser.add_argument("--records", help="JSON file with past items and decisions")
    parser.add_argument("--reports", help="Folder of .md and .html reports; only names and headings are compared")
    parser.add_argument("--json", action="store_true", help="Print the result as JSON")
    args = parser.parse_args(argv)
    routine.configure_output()

    query = {"subject": args.subject, "issue": args.issue, "branch": args.branch, "areas": args.area,
             "repo": args.repo}
    try:
        params = load_params()
        facts = collect(query, params, root or Path.cwd(), args.queue, args.records, args.reports)
        result = judge(query, facts, params)
        print(json.dumps(result, indent=2) if args.json else render(result, params))
    except Exception as exc:  # an unexpected failure must not read as a verdict
        routine.print_error(f"Error: {type(exc).__name__}: {exc}")
        return 2
    return result["exit"]


if __name__ == "__main__":
    sys.exit(main())
