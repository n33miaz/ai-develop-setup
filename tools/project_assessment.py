"""Score a project folder from visible items only, each with evidence and a consequence (issue #1369).

    python tools/project_assessment.py PATH [--repo owner/name] [--lanes FILE] [--lanes-project NAME]
        [--out DIR] [--json]

Project code is never run, links are never followed, secret and login files are never opened (git status
is told to leave them out too, so their changes are not counted) and nothing is written without --out,
which is refused when any part of it is a link.
Git is read as last fetched and never fetches. Unknown items leave the score.

Exit code: 0 assessed, 2 error. Parameters: defaults/project-assessment.toml.
"""

import argparse
import contextlib
import fnmatch
import hashlib
import itertools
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


def is_login_file(name: str) -> bool:
    return name.rstrip(" .").lower() in CREDENTIAL_FILES


def holds_login(folder: Path) -> bool:
    """A profile folder may have any name: a credential file in it gives it away. Only names are listed."""
    try:
        with os.scandir(folder) as found:
            return any(is_login_file(entry.name) for entry in found)
    except OSError:
        return False


def in_login_folder(folder: Path) -> bool:
    """holds_login() for the folder and those above it, short of the home folder and what contains it."""
    home = Path.home()
    above = itertools.takewhile(lambda parent: parent not in (home, *home.parents), folder.parents)
    return any(holds_login(current) for current in (folder, *above))


class Listing(dict):
    """{relative path: size}, plus the identity each file had when it was listed."""

    def __init__(self):
        super().__init__()
        self.identities: dict[str, tuple[int, int]] = {}


def is_link(info: os.stat_result) -> bool:
    # A junction is not a symbolic link to Python, only a reparse point.
    return stat.S_ISLNK(info.st_mode) or bool(getattr(info, "st_file_attributes", 0) & REPARSE_POINT)


def identity_of(info: os.stat_result) -> tuple[int, int]:
    return info.st_dev, info.st_ino


def same_folder(folder: Path, identity: tuple[int, int]) -> bool:
    try:
        info = os.lstat(folder)
    except OSError:
        return False
    return not is_link(info) and stat.S_ISDIR(info.st_mode) and identity_of(info) == identity


def scan(root: Path, params: dict) -> tuple[Listing, bool]:
    """Return ({relative path: size}, complete) of the files that may be looked at, links left out."""
    graph = params["graph"]
    skip = {name.lower() for name in graph["skip_folders"] + params["scan"]["extra_skip_folders"]}
    files = Listing()
    try:
        pending, seen, complete = [(root, "", 0, identity_of(os.lstat(root)))], 0, True
    except OSError:
        return files, False
    while pending:
        folder, prefix, depth, identity = pending.pop()
        budget = graph["max_entries"] - seen
        # Listing goes by name: checked before and after, so a folder swapped for a link contributes nothing.
        if not same_folder(folder, identity):
            complete = False
            continue
        try:
            with os.scandir(folder) as found:
                entries = list(itertools.islice(found, budget + 1))
        except OSError:
            complete = False
            continue
        if len(entries) > budget:
            return files, False
        seen += len(entries)
        if any(is_login_file(entry.name) for entry in entries):
            continue
        listed, folders = [], []
        for entry in sorted(entries, key=lambda entry: entry.name):
            try:
                info = entry.stat(follow_symlinks=False)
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
                        continue
                elif not stat.S_ISREG(info.st_mode):
                    continue
                # On Windows the stat of a directory entry carries no file identity.
                found_as = identity_of(os.lstat(entry.path))
            except OSError:
                complete = False
                continue
            if is_dir:
                folders.append((Path(entry.path), f"{prefix}{entry.name}/", depth + 1, found_as))
            else:
                listed.append((prefix + entry.name, info.st_size, found_as))
        if not same_folder(folder, identity):
            complete = False
            continue
        pending += folders
        for name, size, found_as in listed:
            files[name] = size
            files.identities[name] = found_as
    return files, complete


def read_text(root: Path, name: str, files: Listing, params: dict) -> str | None:
    """Start of a file that scan() listed; None when it cannot be read or is no longer that file."""
    try:
        with open(root / name, "rb") as handle:
            if identity_of(os.fstat(handle.fileno())) != files.identities[name]:
                return None
            return handle.read(params["graph"]["max_file_bytes"]).decode("utf-8", "replace")
    except OSError:
        return None


def handle_path(handle: int) -> str:
    """Where the system says an open file is, whatever has happened to the folders since it was opened."""
    if os.name == "nt":
        import ctypes
        import msvcrt

        buffer = ctypes.create_unicode_buffer(32768)
        length = ctypes.windll.kernel32.GetFinalPathNameByHandleW(
            ctypes.c_void_p(msvcrt.get_osfhandle(handle)), buffer, len(buffer), 0)
        if not 0 < length < len(buffer):
            raise OSError("the location of an open file is not known")
        return "\\\\" + buffer.value[8:] if buffer.value.startswith("\\\\?\\UNC\\") else buffer.value.removeprefix("\\\\?\\")
    if sys.platform == "darwin":
        import fcntl

        return os.fsdecode(fcntl.fcntl(handle, fcntl.F_GETPATH, bytes(1024)).split(b"\0", 1)[0])
    return os.readlink(f"/proc/self/fd/{handle}")


def spelled_out(path: Path) -> Path:
    """The same absolute path without the Windows short names and drive letters that hide the real names."""
    if os.name != "nt":
        return path
    import ctypes

    expanded, buffer = str(path), ctypes.create_unicode_buffer(32768)
    if 0 < ctypes.windll.kernel32.GetLongPathNameW(expanded, buffer, len(buffer)) < len(buffer):
        expanded = buffer.value
    # A mapped or substituted drive stands for another folder; a drive root cannot be swapped.
    return Path(os.path.realpath(path.anchor), expanded[len(path.anchor):])


def opened_at(handle: int, path: Path) -> bool:
    """True when the file open as handle is at this absolute path, so no link led elsewhere."""
    fold = str.casefold if sys.platform == "darwin" else os.path.normcase
    return fold(handle_path(handle)) == fold(str(spelled_out(path)))


def read_unlinked(path: Path) -> str:
    """Text of the regular file at this absolute path, read only when no link led to it."""
    before = os.lstat(path)
    if is_link(before) or not stat.S_ISREG(before.st_mode):
        raise OSError("not a regular file")
    with open(path, "rb") as handle:
        if identity_of(os.fstat(handle.fileno())) != identity_of(before):
            raise OSError("the file changed while being opened")
        if not opened_at(handle.fileno(), path):
            raise OSError("the file was reached through a link")
        return handle.read().decode("utf-8-sig")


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


def json_text(document: str, key: str) -> str:
    """The text at a dotted key of a JSON document; empty when there is none."""
    try:
        value = json.loads(document.removeprefix("\ufeff"))
    except (ValueError, RecursionError):
        return ""
    for part in key.split("."):
        value = value.get(part) if isinstance(value, dict) else None
    return value if isinstance(value, str) else ""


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
                # A manifest cut at the size limit cannot be parsed, so it was not read.
                if text is None or ("json_key" in rule and files[name] > params["graph"]["max_file_bytes"]):
                    unread.append(name)
                    continue
                if "json_key" in rule:
                    text = json_text(text, rule["json_key"])
                if not re.search(rule["contains"], text):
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


def on_pull_requests(workflow: str, params: dict) -> bool:
    """True when the "on:" block has a pull request event, or a push that is not limited to some refs."""
    block, inside = [], False
    for line in workflow.split("\n"):
        line = line.split("#", 1)[0].rstrip()
        start = re.match(r"""["']?on["']?\s*:(.*)""", line)
        if start:
            inside, line = True, start.group(1)
        elif inside and line and not line[0].isspace() and not line.startswith("-"):
            break
        if inside:
            block.append(line)
    trigger = "\n".join(block)
    if any(re.search(rf"\b{event}\b", trigger) for event in params["ci"]["pull_request_events"]):
        return True
    return bool(re.search(r"\bpush\b", trigger)) and not re.search(r"\b(branches|branches-ignore|tags)\b", trigger)


def pull_request_files(texts: dict[str, str], params: dict) -> list[str]:
    """CI files that check a pull request: other systems, triggered workflows and the workflows those call."""
    workflows = [name for name in texts
                 if any(fnmatch.fnmatchcase(name, pattern) for pattern in params["ci"]["workflow_files"])]
    active = [name for name in texts if name not in workflows or on_pull_requests(texts[name], params)]
    for name in active:  # grows while iterating: a called workflow may call another
        called = re.findall(r"""(?m)^[\s-]*uses:\s*["']?\./([^\s"'@]+)""", texts[name])
        active += [other for other in called if other in texts and other not in active]
    return sorted(active)


def yaml_commands(text: str, keys: list[str], under: str | None):
    """(line number, text) of the values of the keys that a CI system executes."""
    lines = text.split("\n")
    key_line = re.compile(r"""((?:-\s+)*)["']?([\w.-]+)["']?\s*:(?:\s+(.*))?$""")
    parents: list[tuple[int, str]] = []
    column = None  # of the executed key whose value goes on in the next lines
    for number, line in enumerate(lines, 1):
        body = line.lstrip(" ")
        indent = len(line) - len(body)
        if column is not None:
            if not body.strip() or body.startswith("#") or indent > column or (indent == column and listed
                                                                               and body.startswith("-")):
                yield number, re.sub(r"^-\s+", "", body)
                continue
            column = None
        match = key_line.match(body.rstrip())
        if not match:
            continue
        found = indent + len(match[1])
        while parents and parents[-1][0] >= found:
            parents.pop()
        executed = match[2] in keys and (not under or any(key == under for _, key in parents))
        parents.append((found, match[2]))
        if not executed:
            continue
        value = re.sub(r"^&\S+\s*", "", (match[3] or "").strip())
        after = next((other.strip() for other in lines[number:] if other.strip()
                      and not other.lstrip().startswith("#")), "")
        # A mapping holds its command under another of the keys.
        if not value and key_line.match(after) and not after.startswith("-"):
            continue
        column, listed = found, not value
        if value and value[0] not in "|>":
            yield number, value if value[0] in "\"'" else re.sub(r"\s#.*", "", value)


def groovy_commands(text: str, steps: list[str]):
    """(line number, text) of the scripts handed to the shell steps of a Jenkinsfile."""
    pattern = (rf"""\b(?:{"|".join(map(re.escape, steps))})\b(?:[ \t]*\(\s*|[ \t]+)(?:\w+\s*:\s*\w+\s*,\s*)*"""
               r"""(?:script\s*:\s*)?('''|\"\"\"|'|")((?:\\.|(?!\1).)*)\1""")
    for match in re.finditer(pattern, text, re.DOTALL):
        if "//" in text[text.rfind("\n", 0, match.start()) + 1:match.start()]:
            continue
        first = text.count("\n", 0, match.start(2)) + 1
        yield from enumerate(match[2].split("\n"), first)


def ci_commands(name: str, text: str, params: dict):
    for rule in params["ci"]["command_fields"]:
        if fnmatch.fnmatchcase(name, rule["file"]):
            if rule.get("groovy"):
                return groovy_commands(text, rule["keys"])
            return yaml_commands(text, rule["keys"], rule.get("under"))
    return iter(())


def runs_tests(line: str, params: dict) -> bool:
    if line.lstrip().startswith(("#", "//")):
        return False
    return any(re.search(pattern, command)
               for command in re.split(r"&&|\|\||;|\|", line)
               if not any(re.search(skip, command) for skip in params["ci"]["install_patterns"])
               for pattern in params["ci"]["test_patterns"])


def check_ci_tests(root: Path, files: Listing, params: dict) -> tuple:
    definitions = [name for name in sorted(files)
                   if any(fnmatch.fnmatchcase(name, pattern) for pattern in params["ci"]["files"])]
    if not definitions:
        return "no", "no CI definition found"
    read = {name: read_text(root, name, files, params) for name in definitions}
    unread = [name for name, text in read.items() if text is None]
    texts = {name: text for name, text in read.items() if text is not None}
    for name in pull_request_files(texts, params):
        for number, line in ci_commands(name, texts[name], params):
            if runs_tests(line, params):
                return "yes", f"{name}:{number}"
    if unread:
        return "unknown", f"not readable: {named(unread, params)}", True
    return "partial", f"no test command run on pull requests in {named(definitions, params)}"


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


def through_link(path: Path) -> bool:
    """True when a part of an absolute path is a link or cannot be checked; missing parts are not links."""
    # From the root down, so that nothing behind a link is looked at.
    for part in (*reversed(path.parents), path):
        try:
            if is_link(os.lstat(part)):
                return True
        except (FileNotFoundError, NotADirectoryError):
            return False
        except OSError:
            return True
    return False


def refuse_linked_output(out: Path) -> None:
    if through_link(out):
        raise RuntimeError(f"--out goes through a link or cannot be checked: {out}")


def absolute(path: str | Path) -> Path | None:
    """abspath(); None when that would drop a link: outside Windows, ".." applies to the link's target."""
    parts = Path(path).absolute().parts
    if os.name != "nt" and any(part == ".." and through_link(Path(*parts[:at])) for at, part in enumerate(parts)):
        return None
    return Path(os.path.abspath(path))


def has_private_part(path: Path, markers: list[str]) -> bool:
    # The name of a network share is part of the drive, not one of the parts.
    share = re.split(r"[\\/]", path.drive)[-1]
    return is_private(path.name, False, markers) or any(is_private(part, True, markers)
                                                        for part in (share, *path.parts[1:-1]))


def lanes_path(lanes: str, params: dict) -> str | None:
    """Real absolute form of --lanes; None when a part of it is private or a link, or it is in a login folder."""
    path, markers = absolute(lanes), params["graph"]["extra_secret_markers"]
    if not path or has_private_part(path, markers) or through_link(path):
        return None
    path = spelled_out(path)
    return None if has_private_part(path, markers) or in_login_folder(path.parent) else str(path)


def read_launches(path: str, params: dict) -> list[dict]:
    text = read_unlinked(Path(path))
    # Checked again: a folder above may have been swapped for a link meanwhile.
    if lanes_path(path, params) != path:
        raise OSError("the path changed while being read")
    if text.lstrip().startswith("["):
        records = json.loads(text)
    else:
        records = []
        for line in routine.git_lines(text):
            # A log being appended to may end in a cut line.
            with contextlib.suppress(ValueError):
                records.append(json.loads(line))
    return [record for record in records if isinstance(record, dict)]


def check_redo_rate(lanes: str | None, project: str | None, params: dict) -> tuple:
    rules = params["redo"]
    if not lanes:
        return "unknown", "no --lanes file given"
    path = lanes_path(lanes, params)
    if not path:
        return "unknown", "--lanes names a secret or login path, or goes through a link: not opened"
    try:
        records = read_launches(path, params)
    except (OSError, ValueError) as exc:
        # Access may come back with the same size and time, so a failed read is not kept.
        return "unknown", f"--lanes file not readable: {type(exc).__name__}", isinstance(exc, OSError)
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


def utf8_only(text: str) -> str:
    """Refuse git output that lost bytes when decoded: an exclusion built from it would miss its target."""
    if "\ufffd" in text:
        raise RuntimeError("git reported a name that is not valid UTF-8")
    return text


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
            # Every scope: an inherited filter may name a program relative to the checkout.
            key = utf8_only(line.partition("\t")[2])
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


def private_pathspecs(folder: Path, params: dict) -> list[str]:
    """Exclusions that keep git status from reading what is_private() and scan() never open."""
    markers = [*SECRET_MARKERS, *params["graph"]["extra_secret_markers"]]
    names = [*SECRET_NAMES, *CREDENTIAL_FILES, *(f"{prefix}*" for prefix in SECRET_PREFIXES),
             *(f"*.{extension}" for extension in SECRET_EXTENSIONS), *(f"*{marker}*" for marker in markers)]
    patterns = [f"**/{name}{inside}" for name in names for inside in ("", "/**")]
    patterns += [f"**/{name}*/**" for name in CONFIG_DIRS]
    specs = [f":(exclude,icase,glob){pattern}" for pattern in sorted(patterns)]
    # Profile folders with any name. Without --exclude-standard, ignored login files are listed too.
    listing = routine.run_git(folder, ["ls-files", "-z", "--cached", "--others", "--",
                                       *(f":(icase,glob)**/{name}" for name in sorted(CREDENTIAL_FILES))])
    if listing.returncode != 0:
        raise RuntimeError("git ls-files failed")
    profiles = {utf8_only(name).rpartition("/")[0] for name in listing.stdout.split("\0") if name}
    if "" in profiles:
        raise RuntimeError("a worktree holds the login of a command line tool")
    return specs + [f":(exclude,literal){profile}" for profile in sorted(profiles)]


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
    # The host itself, as a URL or as user@host:path; the same text inside a path is another server.
    host = r"(?:(?:https?|ssh|git)://(?:[^/@]*@)?(?i:github\.com)(?::\d+)?/|(?:[^/@:]+@)?(?i:github\.com):/?)"
    match = re.match(host + r"([\w.-]+/[\w.-]+?)(?:\.git)?/?$", url)
    return match.group(1) if match else None


def gh_records(path: str, jq: str, token: str) -> list[dict]:
    result = routine.run_gh(["api", path, "--paginate", "--jq", jq], token=token)
    if result.returncode != 0:
        raise RuntimeError(" ".join(result.stderr.split()) or "gh failed")
    return routine.parse_json_lines(result.stdout)


def check_base_green(repo: str | None, ref: str, commit: str, params: dict) -> tuple[str, str, bool]:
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
    unproven = sorted(f"{name} ({state})" for name, state in results
                      if state not in params["git"]["green_conclusions"])
    if unproven:
        return "unknown", f"{ref}: not successful: {', '.join(unproven[:3])}; {url}", True
    return "yes", f"{ref}: {len(results)} checks without failure; {url}", False


def check_loose_work(root: Path, repo: str | None, base: str, params: dict) -> tuple[str, str, bool]:
    if not base:
        return "unknown", "not applicable: not a git repository", False
    try:
        trees = prior_work.read_worktrees(root, lambda folder: private_pathspecs(folder, params))
        branches = prior_work.read_branches(root, base)
    except (OSError, RuntimeError, ValueError) as exc:
        return "unknown", f"git not readable: {type(exc).__name__}", True
    pending = [tree for tree in trees if tree["files"] or tree["unpushed"]]
    local = f"{len(pending)} dirty or unpushed worktrees"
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
    dirty = [Path(tree["path"]).name for tree in pending if tree["files"] or tree["head"] not in merged_tips]
    local = f"{len(dirty)} dirty or unpushed worktrees"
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
    kept = {item["id"]: item for item in stored["items"]
            if not params["items"][item["id"]].get("live", False)} if stored else {}
    checks = {"test_command_discoverable": lambda: check_test_command(root, files, params),
              "ci_runs_tests": lambda: check_ci_tests(root, files, params),
              "agent_instructions": lambda: check_instructions(files, params),
              "test_files_per_source_file": lambda: check_test_ratio(files, params),
              "no_large_source_files": lambda: check_large_files(files, params)}
    files, complete = scan(root, params) if checks.keys() - kept.keys() else (Listing(), True)
    if not complete:
        # Transient: a folder that could not be listed now may be listable on the next run.
        checks = {key: lambda: ("unknown", "the folder could not be listed completely", True) for key in checks}
    checks["base_branch_green"] = lambda: check_base_green(repo, ref, commit, params)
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
    path = lanes_path(lanes, params) if lanes else None
    if path:
        with contextlib.suppress(OSError):
            info = os.stat(path)
            seen = [path, info.st_size, info.st_mtime_ns]
    return hashlib.sha256(json.dumps([repo, seen, project, params], sort_keys=True).encode()).hexdigest()


def stored_item_fits(item: dict, key: str, params: dict) -> bool:
    rule = params["items"][key]
    return (item["id"] == key and item["live"] is rule.get("live", False) and item["weight"] == rule["weight"]
            and item["status"] in ("yes", "partial", "no", "unknown")
            and all(isinstance(item[field], str) for field in ("title", "evidence", "consequence")))


def reusable(stored: dict | None, commit: str, key: str, now: datetime, params: dict) -> bool:
    try:
        days = (now - datetime.fromisoformat(stored["assessed_at"])).total_seconds() / 86400
        return (bool(commit) and stored["commit"] == commit and stored["inputs"] == key and not stored["transient"]
                and 0 <= days <= params["score"]["max_age_days"]
                and len(stored["items"]) == len(params["items"])
                and all(stored_item_fits(item, name, params)
                        for item, name in zip(stored["items"], params["items"], strict=True)))
    except (KeyError, TypeError, ValueError):
        return False


def run(path: Path, params: dict, repo: str | None = None, lanes: str | None = None, project: str | None = None,
        out: Path | None = None, now: datetime | None = None) -> dict:
    root = path.resolve()
    if not root.is_dir():
        raise RuntimeError(f"not a folder: {path}")
    if any(part.lower().startswith(CONFIG_DIRS) for part in root.parts) or in_login_folder(root):
        raise RuntimeError("this folder holds the login of a command line tool and is not assessed")
    if out:
        given, out = out, absolute(out)
        if not out:
            raise RuntimeError(f"--out goes through a link or cannot be checked: {given}")
        refuse_linked_output(out)
    now = now or datetime.now(timezone.utc)
    with inert_git(root):
        repo = repo or origin_repo(root)
        ref, commit = find_base(root, params)
        key = input_key(repo, lanes, project, params)
        stored_at = out / f"{root.name}-{hashlib.sha256(str(root).encode()).hexdigest()[:8]}.json" if out else None
        stored = None
        if stored_at:
            with contextlib.suppress(OSError, ValueError):
                if not through_link(out):
                    stored = json.loads(read_unlinked(stored_at))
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
                # Nothing is written until the new file is known to be in the folder that was checked.
                if not opened_at(stream.fileno(), Path(partial)):
                    raise RuntimeError(f"--out goes through a link or cannot be checked: {out}")
                stream.write(json.dumps(result, indent=2))
            # Checked again: a folder swapped for a link meanwhile would receive the report. One swapped after
            # this does not hold the temporary file, so the replacement fails.
            refuse_linked_output(out)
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
