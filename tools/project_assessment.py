"""Score a project folder from visible items only, each with evidence and a consequence (issue #1369).

    python tools/project_assessment.py PATH [--repo owner/name] [--lanes FILE] [--lanes-project NAME]
        [--out DIR] [--json]

Project code is never run, links are never followed, secret and login files are never opened and nothing
is written without --out. Git is read as last fetched and never fetches. Unknown items leave the score.

Exit code: 0 assessed, 2 error. Parameters: defaults/project-assessment.toml.
"""

import argparse
import contextlib
import fnmatch
import hashlib
import json
import os
import re
import stat
import sys
import tempfile
import tomllib
from datetime import datetime, timezone
from pathlib import Path

import prior_work
import routine

DEFAULTS = Path(__file__).resolve().parent.parent / "defaults"
CONFIG = DEFAULTS / "project-assessment.toml"

# Mirrors the fixed rules of crates/core/src/graph/scan.rs and cli_login.rs; not parameters.
SECRET_MARKERS = ("secret", "credential", "password", "passwd", "token")
SECRET_EXTENSIONS = {"env", "pem", "key", "pfx", "p12", "ppk", "kdbx", "jks", "keystore", "gpg", "asc"}
SECRET_PREFIXES = (".env", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519")
SECRET_NAMES = {".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker", ".npmrc", ".netrc", "_netrc", ".pypirc"}
CONFIG_DIRS = (".claude", ".codex", ".copilot", ".gemini", ".qwen")
CREDENTIAL_FILES = {".claude.json", ".credentials.json", "auth.json", "oauth_creds.json"}
REPARSE_POINT = 0x400


def load_params(path: Path = CONFIG) -> dict:
    return {**prior_work.load_params(path), "graph": prior_work.load_params(DEFAULTS / "graph-scan.toml")}


def is_private(name: str, is_dir: bool, markers: list[str]) -> bool:
    """True for a name the product never opens: a secret or the login of a command line tool."""
    lower = name.rstrip(" .").lower()
    return ((is_dir and lower.startswith(CONFIG_DIRS)) or lower in SECRET_NAMES or lower in CREDENTIAL_FILES
            or lower.startswith(SECRET_PREFIXES) or ("." in lower and lower.rsplit(".", 1)[1] in SECRET_EXTENSIONS)
            or any(marker.lower() in lower for marker in (*SECRET_MARKERS, *markers)))


class Listing(dict):
    """{relative path: size}, plus the identity each file had when it was listed."""

    def __init__(self):
        super().__init__()
        self.identities: dict[str, tuple[int, int]] = {}


def is_link(info: os.stat_result) -> bool:
    # A junction is not a symbolic link to Python, only a reparse point.
    return stat.S_ISLNK(info.st_mode) or bool(getattr(info, "st_file_attributes", 0) & REPARSE_POINT)


def scan(root: Path, params: dict) -> tuple[Listing, bool]:
    """Return ({relative path: size}, complete) of the files that may be looked at, links left out."""
    graph = params["graph"]
    skip = {name.lower() for name in graph["skip_folders"] + params["scan"]["extra_skip_folders"]}
    files = Listing()
    pending, seen, complete = [(root, "", 0)], 0, True
    while pending:
        folder, prefix, depth = pending.pop()
        try:
            with os.scandir(folder) as found:
                entries = sorted(found, key=lambda entry: entry.name)
        except OSError:
            complete = False
            continue
        for entry in entries:
            seen += 1
            if seen > graph["max_entries"]:
                return files, False
            try:
                info = entry.stat(follow_symlinks=False)
            except OSError:
                complete = False
                continue
            if is_link(info):
                continue
            is_dir = stat.S_ISDIR(info.st_mode)
            if is_private(entry.name, is_dir, graph["extra_secret_markers"]):
                continue
            if is_dir:
                if entry.name.lower() in skip:
                    continue
                if depth + 1 >= graph["max_depth"]:
                    complete = False
                else:
                    pending.append((Path(entry.path), f"{prefix}{entry.name}/", depth + 1))
            elif stat.S_ISREG(info.st_mode):
                try:
                    # On Windows the stat of a directory entry carries no file identity.
                    identity = os.lstat(entry.path)
                except OSError:
                    complete = False
                    continue
                files[prefix + entry.name] = info.st_size
                files.identities[prefix + entry.name] = (identity.st_dev, identity.st_ino)
    return files, complete


def read_text(root: Path, name: str, files: Listing, params: dict) -> str | None:
    """Start of a file that scan() listed; None when it cannot be read or is no longer that file."""
    try:
        with open(root / name, "rb") as handle:
            info = os.fstat(handle.fileno())
            if (info.st_dev, info.st_ino) != files.identities[name]:
                return None
            return handle.read(params["graph"]["max_file_bytes"]).decode("utf-8", "replace")
    except OSError:
        return None


def named(names: list[str], params: dict) -> str:
    cap = params["limits"]["evidence_names"]
    more = f" (+{len(names) - cap} more)" if len(names) > cap else ""
    return ", ".join(names[:cap]) + more


def source_files(files: dict[str, int], params: dict) -> tuple[list[str], list[str]]:
    """Split the source files into (tests, others)."""
    tests, others = [], []
    extensions = tuple("." + extension for extension in params["tests"]["source_extensions"])
    for name in sorted(files):
        if name.endswith(extensions):
            is_test = any(fnmatch.fnmatchcase(name, pattern) for pattern in params["tests"]["file_patterns"])
            (tests if is_test else others).append(name)
    return tests, others


def check_test_command(root: Path, files: Listing, params: dict) -> tuple:
    found: dict[str, str] = {}
    unread: list[str] = []
    # Shallowest first, so the evidence names the file closest to the root.
    for name in sorted(files, key=lambda name: (name.count("/"), name)):
        for rule in params["tests"]["commands"]:
            if rule["command"] in found or not fnmatch.fnmatchcase(name.rsplit("/", 1)[-1], rule["file"]):
                continue
            if "contains" in rule:
                text = read_text(root, name, files, params)
                if text is None:
                    unread.append(name)
                if text is None or not re.search(rule["contains"], text):
                    continue
            found[rule["command"]] = name
    if found:
        return "yes", named([f"{command} ({name})" for command, name in found.items()], params)
    if unread:
        return "unknown", f"not readable: {named(unread, params)}", True
    tests = source_files(files, params)[0]
    if tests:
        return "partial", f"{len(tests)} test files, no declared command: {named(tests, params)}"
    return "no", "no manifest declares a test command"


def check_ci_tests(root: Path, files: Listing, params: dict) -> tuple:
    definitions = [name for name in sorted(files)
                   if any(fnmatch.fnmatchcase(name, pattern) for pattern in params["ci"]["files"])]
    if not definitions:
        return "no", "no CI definition found"
    unread = []
    for name in definitions:
        text = read_text(root, name, files, params)
        if text is None:
            unread.append(name)
            continue
        for number, line in enumerate(text.split("\n"), 1):
            if not line.lstrip().startswith(("#", "//", "- name:", "name:")) and any(
                    re.search(pattern, line) for pattern in params["ci"]["test_patterns"]):
                return "yes", f"{name}:{number}"
    if unread:
        return "unknown", f"not readable: {named(unread, params)}", True
    return "partial", f"no test command in {named(definitions, params)}"


def check_instructions(files: dict, params: dict) -> tuple[str, str]:
    rules = params["instructions"]
    found = [name for name in rules["files"] if name in files]
    if not found:
        return "no", "none of " + ", ".join(rules["files"])
    status = "yes" if any(files[name] >= rules["min_bytes"] for name in found) else "partial"
    return status, ", ".join(f"{name} ({files[name]} bytes)" for name in found)


def check_test_ratio(files: dict, params: dict) -> tuple[str, str]:
    tests, others = source_files(files, params)
    if not others:
        return "unknown", "not applicable: no source files outside tests"
    ratio = len(tests) / len(others)
    status = "yes" if ratio >= params["tests"]["ratio_yes"] else "partial" if tests else "no"
    return status, f"{len(tests)} test files / {len(others)} source files = {ratio:.2f}"


def check_large_files(files: dict, params: dict) -> tuple[str, str]:
    tests, others = source_files(files, params)
    total = len(tests) + len(others)
    if not total:
        return "unknown", "not applicable: no source files"
    limit = params["large_files"]["max_bytes"]
    large = sorted((name for name in tests + others if files[name] > limit), key=files.get, reverse=True)
    if not large:
        return "yes", f"0 of {total} source files above {limit} bytes"
    status = "partial" if len(large) / total <= params["large_files"]["partial_max"] else "no"
    return status, f"{len(large)} of {total} source files above {limit} bytes: {named(large, params)}"


def lanes_path(lanes: str) -> str | None:
    """Absolute form of --lanes; None when it names a secret or a login folder, or goes through a link."""
    path = Path(os.path.abspath(lanes))
    folders = [part.rstrip(" .").lower() for part in path.parts[1:-1]]
    if is_private(path.name, False, []) or any(
            part.startswith(CONFIG_DIRS) or part in SECRET_NAMES for part in folders):
        return None
    # From the root down, so that nothing behind a link is looked at.
    for part in (*reversed(path.parents), path):
        try:
            if is_link(os.lstat(part)):
                return None
        except OSError:
            break
    return str(path)


def read_launches(path: str) -> list[dict]:
    text = Path(path).read_text(encoding="utf-8-sig")
    if text.lstrip().startswith("["):
        records = json.loads(text)
    else:
        records = []
        for line in routine.git_lines(text):
            # A log being appended to may end in a cut line.
            with contextlib.suppress(ValueError):
                records.append(json.loads(line))
    return [record for record in records if isinstance(record, dict)]


def check_redo_rate(lanes: str | None, project: str | None, params: dict) -> tuple[str, str]:
    rules = params["redo"]
    if not lanes:
        return "unknown", "no --lanes file given"
    path = lanes_path(lanes)
    if not path:
        return "unknown", "--lanes names a secret or login path, or goes through a link: not opened"
    try:
        records = read_launches(path)
    except (OSError, ValueError) as exc:
        return "unknown", f"--lanes file not readable: {type(exc).__name__}"
    subjects = []
    for record in records:
        name = next((record[key] for key in rules["name_fields"] if isinstance(record.get(key), str)), None)
        if (not name or any(key in record for key in rules["event_fields"])
                or any(record.get(key) in rules["ignore_kinds"] for key in rules["kind_fields"])
                or any(fnmatch.fnmatchcase(name, pattern) for pattern in rules["ignore_patterns"])
                or (project and project not in [record.get(key) for key in rules["project_fields"]])):
            continue
        for pattern in rules["strip_patterns"]:
            name = re.sub(pattern, "", name)
        subjects.append(name)
    if len(subjects) < rules["min_launches"]:
        return "unknown", f"{len(subjects)} launches, fewer than {rules['min_launches']}"
    extra = len(subjects) - len(set(subjects))
    share = extra / len(subjects)
    status = "yes" if share <= rules["yes_max"] else "partial" if share <= rules["partial_max"] else "no"
    scope = f"project {project}" if project else "every project in the file"
    return status, f"{extra} of {len(subjects)} launches repeat earlier work ({share:.0%}, {scope})"


def git_out(root: Path, *args: str) -> str:
    result = routine.run_git(root, list(args))
    return result.stdout.strip() if result.returncode == 0 else ""


def sq_quote(text: str) -> str:
    """Quoting that git expects in GIT_CONFIG_PARAMETERS."""
    return "'" + text.replace("'", "'\\''").replace("!", "'\\!'") + "'"


@contextlib.contextmanager
def inert_git(root: Path):
    """Keep git from running anything the project configures: monitor, hooks and content filters."""
    overrides = {"core.fsmonitor": "false", "core.hooksPath": os.devnull, "diff.ignoreSubmodules": "all"}
    # A linked worktree may configure filters of its own, and its status is read too.
    worktrees = routine.parse_worktrees(git_out(root, "worktree", "list", "--porcelain"))
    for folder in [root, *(Path(tree["path"]) for tree in worktrees)]:
        listing = git_out(folder, "config", "--includes", "--show-scope", "--name-only", "--get-regexp", r"^filter\.")
        for line in routine.git_lines(listing):
            scope, _, key = line.partition("\t")
            if scope in ("local", "worktree"):
                overrides[key] = "false" if key.endswith(".required") else ""
    saved = os.environ.copy()
    # A missing object of a partial clone would otherwise run the remote's program; old git ignores the first.
    os.environ["GIT_NO_LAZY_FETCH"] = "1"
    os.environ["GIT_ALLOW_PROTOCOL"] = "none"
    # One variable for all: Windows drops a variable set to an empty value, which a disabled filter needs.
    pairs = [f"{sq_quote(key)}={sq_quote(value)}" for key, value in overrides.items()]
    os.environ["GIT_CONFIG_PARAMETERS"] = " ".join(filter(None, [saved.get("GIT_CONFIG_PARAMETERS"), *pairs]))
    try:
        yield
    finally:
        os.environ.clear()
        os.environ.update(saved)


def find_base(root: Path, params: dict) -> tuple[str, str]:
    """Return (ref, commit) of the base branch; two empty texts when the folder is not a repository."""
    if not (root / ".git").exists():
        return "", ""
    names = params["git"]["base_branches"]
    for ref in [f"origin/{name}" for name in names] + names + ["HEAD"]:
        commit = git_out(root, "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}")
        if commit:
            return ref, commit
    return "", ""


def origin_repo(root: Path) -> str | None:
    url = git_out(root, "remote", "get-url", "origin") if (root / ".git").exists() else ""
    match = re.search(r"github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$", url)
    return match.group(1) if match else None


def gh_records(path: str, jq: str, token: str) -> list[dict]:
    result = routine.run_gh(["api", path, "--paginate", "--jq", jq], token=token)
    if result.returncode != 0:
        raise RuntimeError(" ".join(result.stderr.split()) or "gh failed")
    return routine.parse_json_lines(result.stdout)


def check_base_green(repo: str | None, ref: str, commit: str) -> tuple[str, str, bool]:
    """Return (status, evidence, transient) from the latest runs and statuses of the base commit."""
    if not repo or not commit:
        return "unknown", "no GitHub repository or base commit", False
    url = f"https://github.com/{repo}/commit/{commit}"
    try:
        token = routine.get_gh_token()
        api = f"repos/{repo}/commits/{commit}"
        runs = gh_records(f"repos/{repo}/actions/runs?head_sha={commit}&per_page=100",
                          ".workflow_runs[] | {id: .id, workflow: .workflow_id, name: .name, event: .event, "
                          "conclusion: .conclusion}", token)
        results = [(run.get("name"), run.get("conclusion")) for run in routine.newest_runs(runs).values()]
        checks = gh_records(f"{api}/check-runs?per_page=100",
                            '.check_runs[] | select(.app.slug != "github-actions") | '
                            "{name: .name, conclusion: .conclusion}", token)
        results += [(check["name"], check.get("conclusion")) for check in checks]
        for status in gh_records(f"{api}/status?per_page=100", ".statuses[] | {context: .context, state: .state}",
                                 token):
            state = {"pending": None, "error": "failure"}.get(status["state"], status["state"])
            results.append((status["context"], state))
    except (RuntimeError, OSError, KeyError) as exc:
        return "unknown", f"gh not readable: {str(exc)[:120]}", True
    failed = sorted(str(name) for name, state in results if state in routine.FAILED_CONCLUSIONS)
    waiting = sum(state is None for _, state in results)
    if failed:
        return "no", f"{ref}: failed {', '.join(failed[:3])}; {url}", waiting > 0
    if waiting:
        return "partial", f"{ref}: {waiting} pending; {url}", True
    if not results:
        return "unknown", f"{ref}: no checks recorded; {url}", True
    return "yes", f"{ref}: {len(results)} checks without failure; {url}", False


def check_loose_work(root: Path, repo: str | None, base: str, params: dict) -> tuple[str, str, bool]:
    if not base:
        return "unknown", "not applicable: not a git repository", False
    try:
        trees = prior_work.read_worktrees(root)
        branches = prior_work.read_branches(root, base)
    except (OSError, RuntimeError, ValueError) as exc:
        return "unknown", f"git not readable: {type(exc).__name__}", True
    dirty = [Path(tree["path"]).name for tree in trees if tree["files"] or tree["unpushed"]]
    local = f"{len(dirty)} dirty or unpushed worktrees"
    if not repo:
        return "unknown", f"{local}; no GitHub repository to match branches with pull requests", False
    limit = params["limits"]["pull_requests"]
    try:
        result = routine.run_gh(["pr", "list", "--repo", repo, "--state", "all", "--limit", str(limit), "--json",
                                 "state,headRefName,headRefOid,isCrossRepository"], token=routine.get_gh_token())
        if result.returncode != 0:
            raise RuntimeError("gh pr list failed")
        prs = json.loads(result.stdout)
    except (OSError, RuntimeError, ValueError):
        return "unknown", f"{local}; pull requests not readable", True
    open_names = {pr["headRefName"] for pr in prs if pr["state"] == "OPEN" and not pr["isCrossRepository"]}
    merged_tips = {pr["headRefOid"] for pr in prs if pr["state"] == "MERGED"}
    base_names = {*params["git"]["base_branches"], "HEAD"}
    orphans = [name for name, tip in branches
               if name not in open_names and name not in base_names and tip not in merged_tips]
    if orphans and len(prs) >= limit:
        return "unknown", f"{local}; pull requests reached the limit of {limit}", False
    count = len(dirty) + len(orphans)
    status = "yes" if not count else "partial" if count <= params["loose_work"]["partial_max"] else "no"
    evidence = local + (f" ({named(dirty, params)})" if dirty else "")
    evidence += f"; {len(orphans)} unmerged branches without open PR"
    return status, evidence + (f" ({named(orphans, params)})" if orphans else ""), False


def score(items: list[dict], params: dict) -> dict:
    credit = {"yes": 1, "partial": params["score"]["partial_credit"], "no": 0}
    counted = [item for item in items if item["status"] in credit]
    earned = sum(item["weight"] * credit[item["status"]] for item in counted)
    applicable = sum(item["weight"] for item in counted)
    percent = round(100 * earned / applicable) if applicable else None
    return {"earned": earned, "applicable": applicable, "percent": percent}


def assess(root: Path, params: dict, repo: str | None, lanes: str | None, project: str | None,
           ref: str, commit: str, stored: dict | None = None) -> dict:
    """Judge every item, or only the live ones when a reusable stored result supplies the others."""
    kept = {item["id"]: item for item in stored["items"] if not item["live"]} if stored else {}
    checks = {"test_command_discoverable": lambda: check_test_command(root, files, params),
              "ci_runs_tests": lambda: check_ci_tests(root, files, params),
              "agent_instructions": lambda: check_instructions(files, params),
              "test_files_per_source_file": lambda: check_test_ratio(files, params),
              "no_large_source_files": lambda: check_large_files(files, params)}
    files, complete = scan(root, params) if checks.keys() - kept.keys() else (Listing(), True)
    if not complete:
        checks = {key: lambda: ("unknown", "the folder could not be listed completely") for key in checks}
    checks["base_branch_green"] = lambda: check_base_green(repo, ref, commit)
    checks["no_loose_work"] = lambda: check_loose_work(root, repo, ref, params)
    checks["low_redo_rate"] = lambda: check_redo_rate(lanes, project, params)
    items, transient = [], False
    for key, rule in params["items"].items():
        if key in kept:
            items.append(kept[key])
            continue
        status, evidence, *rest = checks[key]()
        transient = transient or any(rest)
        items.append({"id": key, "title": key.replace("_", " "), "status": status, "weight": rule["weight"],
                      "live": rule.get("live", False), "evidence": evidence,
                      "consequence": rule.get(status, params["score"]["unknown_consequence"])})
    return {"project": root.name, "base": ref, "commit": commit, "score": score(items, params), "items": items,
            "transient": transient}


def input_key(repo: str | None, lanes: str | None, project: str | None, params: dict) -> str:
    """Fingerprint of everything besides the commit that a stored result depends on."""
    seen = None
    path = lanes_path(lanes) if lanes else None
    if path:
        with contextlib.suppress(OSError):
            info = os.stat(path)
            seen = [path, info.st_size, info.st_mtime_ns]
    return hashlib.sha256(json.dumps([repo, seen, project, params], sort_keys=True).encode()).hexdigest()


def reusable(stored: dict | None, commit: str, key: str, now: datetime, params: dict) -> bool:
    try:
        days = (now - datetime.fromisoformat(stored["assessed_at"])).total_seconds() / 86400
        return (bool(commit) and stored["commit"] == commit and stored["inputs"] == key and not stored["transient"]
                and 0 <= days <= params["score"]["max_age_days"]
                and [item["id"] for item in stored["items"]] == list(params["items"]))
    except (KeyError, TypeError, ValueError):
        return False


def run(path: Path, params: dict, repo: str | None = None, lanes: str | None = None, project: str | None = None,
        out: Path | None = None, now: datetime | None = None) -> dict:
    root = path.resolve()
    if not root.is_dir():
        raise RuntimeError(f"not a folder: {path}")
    if any(part.lower().startswith(CONFIG_DIRS) for part in root.parts):
        raise RuntimeError("this folder holds the login of a command line tool and is not assessed")
    now = now or datetime.now(timezone.utc)
    with inert_git(root):
        repo = repo or origin_repo(root)
        ref, commit = find_base(root, params)
        key = input_key(repo, lanes, project, params)
        stored_at = out / f"{root.name}-{hashlib.sha256(str(root).encode()).hexdigest()[:8]}.json" if out else None
        stored = None
        if stored_at and stored_at.is_file():
            with contextlib.suppress(OSError, ValueError):
                stored = json.loads(stored_at.read_text(encoding="utf-8"))
        if reusable(stored, commit, key, now, params):
            # Not written back: the age keeps counting from the full assessment.
            return {**stored, **assess(root, params, repo, lanes, project, ref, commit, stored), "reused": True}
        result = assess(root, params, repo, lanes, project, ref, commit)
    result.update(assessed_at=now.isoformat(timespec="seconds"), inputs=key)
    if stored_at:
        out.mkdir(parents=True, exist_ok=True)
        # A new name, created exclusively: whatever already sits in the folder is never written through.
        handle, partial = tempfile.mkstemp(suffix=".part", dir=out)
        try:
            with open(handle, "w", encoding="utf-8") as stream:
                stream.write(json.dumps(result, indent=2))
            os.replace(partial, stored_at)
        finally:
            with contextlib.suppress(FileNotFoundError):
                os.unlink(partial)
    return {**result, "reused": False}


def render(result: dict, params: dict) -> str:
    total, width = result["score"], params["limits"]["width"]
    value = "n/a" if total["percent"] is None else f"{total['percent']}%"
    base = f"{result['base']} {result['commit'][:12]}" if result["commit"] else "no git base"
    live = ", ".join(item["title"] for item in result["items"] if item["live"])
    source = f" (stored result; read now: {live or 'nothing'})" if result["reused"] else ""
    lines = [f"project: {result['project']} | base: {base} | assessed: {result['assessed_at'][:10]}{source}",
             f"score: {value} ({total['earned']:g} of {total['applicable']} applicable points)"]
    for item in result["items"]:
        lines += [f"[{item['status']}] {item['title']} (weight {item['weight']})",
                  f"    evidence: {item['evidence']}", f"    next task: {item['consequence']}"]
    left_out = [item["title"] for item in result["items"] if item["status"] == "unknown"]
    lines.append(f"left out of the score: {', '.join(left_out) or 'nothing'}")
    return "\n".join(routine.cap_lines(" ".join(line.split()) if not line.startswith(" ") else line, 1, width)
                     for line in lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="project_assessment", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("path", help="Project folder")
    parser.add_argument("--repo", type=routine.repo_arg, help="GitHub owner/name (default: the folder's origin)")
    parser.add_argument("--lanes", help="JSON lines or JSON array of work launches, for the redo rate")
    parser.add_argument("--lanes-project", help="Count only the launches of this project")
    parser.add_argument("--out", type=Path, help="Folder where the result is stored and reused")
    parser.add_argument("--json", action="store_true", help="Print the result as JSON")
    args = parser.parse_args(argv)
    routine.configure_output()
    try:
        params = load_params()
        result = run(Path(args.path), params, args.repo, args.lanes, args.lanes_project, args.out)
        print(json.dumps(result, indent=2) if args.json else render(result, params))
    except (OSError, RuntimeError, ValueError, tomllib.TOMLDecodeError) as exc:
        routine.print_error(f"Error: {exc}")
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
