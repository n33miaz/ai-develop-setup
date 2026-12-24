"""Single-writer owner inbox: a JSON store and the markdown task list rendered from it.

Commands, file format, sync rules and parameters: `docs/inbox.md` and `defaults/inbox.toml`.
Exit code 0 on success, 1 on a refused or failed operation, 2 on usage errors.
`handoff` exits 0 even when the inbox is unavailable.
"""

import argparse
import contextlib
import copy
import datetime
import json
import os
import re
import sys
import tempfile
import time
import tomllib
import unicodedata
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "defaults" / "inbox.toml"

MARKER = re.compile(r"\s*<!--\s*inbox:(\d+)\s*-->")
HEADER = re.compile(r"^#\s.*<!--\s*inbox-rev:(\d+)\s*-->\s*$")
BULLET = re.compile(r"^\s*(?:(?:[-*+]|\d{1,3}[.)])(?:\s+|$))?(?:\[([ xX])\](?:\s+|$))?")
DUE = re.compile(r"(?:^|\s)due:(\d{4}-\d{2}-\d{2})$")


class InboxError(Exception):
    pass


def load_config(path=CONFIG, overrides=None):
    try:
        with open(path, "rb") as fh:
            config = tomllib.load(fh)
        # A custom config written before this section existed keeps working.
        with open(CONFIG, "rb") as fh:
            config["handoff"] = {**tomllib.load(fh)["handoff"], **config.get("handoff", {})}
        return _checked_config(config, overrides)
    except (tomllib.TOMLDecodeError, KeyError, TypeError, AttributeError, re.error) as error:
        raise InboxError("invalid inbox config %s: %s" % (path, error)) from None


def _positive_int(value, name, minimum):
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise InboxError("%s must be an integer of at least %d" % (name, minimum))


def _checked_config(config, overrides):
    for key, value in (overrides or {}).items():
        if value is not None:
            config["paths"][key] = str(value)
    names = ("store", "markdown", "lock")
    if not all(isinstance(config["paths"].get(k), str) and config["paths"][k].strip() for k in names):
        raise InboxError("paths.store, paths.markdown and paths.lock must be non-empty strings")
    paths = {k: Path(os.path.realpath(os.path.expanduser(config["paths"][k]))) for k in names}
    if len({os.path.normcase(p) for p in paths.values()}) != len(paths):
        raise InboxError("store, markdown and lock must be different files")
    config["paths"] = paths
    title = config["markdown"]["title"]
    if not isinstance(title, str) or not title.strip() or title != title.strip() or "<!--" in title or len(title.splitlines()) != 1:
        raise InboxError("markdown.title must be one non-empty line without '<!--'")
    priorities = config["items"]["priorities"]
    if not isinstance(priorities, list) or not priorities or not all(
        isinstance(p, str) and p and not re.search(r"\s", p) for p in priorities
    ):
        raise InboxError("items.priorities must be a list of names without whitespace")
    timeout = config["sync"]["lock_timeout_seconds"]
    if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not 0 <= timeout < float("inf"):
        raise InboxError("sync.lock_timeout_seconds must be a finite number of at least 0")
    if config["items"]["default_priority"] not in priorities:
        raise InboxError("items.default_priority is not one of items.priorities")
    _positive_int(config["check"]["max_file_bytes"], "check.max_file_bytes", 1)
    _positive_int(config["sync"]["write_attempts"], "sync.write_attempts", 1)
    _positive_int(config["sync"]["max_removed_lines"], "sync.max_removed_lines", 0)
    _positive_int(config["handoff"]["max_lines"], "handoff.max_lines", 1)
    _positive_int(config["handoff"]["max_line_chars"], "handoff.max_line_chars", 20)
    _positive_int(config["handoff"]["due_soon_days"], "handoff.due_soon_days", 0)
    re.compile(config["check"]["denied_path_pattern"], re.I)
    return config


@contextlib.contextmanager
def locked(config):
    """Hold an exclusive OS lock on the lock file; the OS releases it if the process dies."""
    path = config["paths"]["lock"]
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    deadline = time.monotonic() + config["sync"]["lock_timeout_seconds"]
    with open(path, "a+b") as fh:
        while True:
            try:
                _lock(fh, True)
                break
            except OSError:
                if time.monotonic() >= deadline:
                    raise InboxError("inbox is locked by another writer: %s" % path) from None
                time.sleep(0.05)
        try:
            yield
        finally:
            _lock(fh, False)


def _lock(fh, acquire):
    if os.name == "nt":
        import msvcrt

        fh.seek(0)
        msvcrt.locking(fh.fileno(), msvcrt.LK_NBLCK if acquire else msvcrt.LK_UNLCK, 1)
    else:
        import fcntl

        fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB if acquire else fcntl.LOCK_UN)


def read_text(path):
    try:
        return path.read_bytes().decode("utf-8-sig").replace("\r\n", "\n")
    except FileNotFoundError:
        return None
    except UnicodeDecodeError:
        raise InboxError("%s is not UTF-8; nothing was changed" % path) from None


def write_atomic(path, text, attempts, unchanged=None):
    """Replace `path` in one step. Returns False if `unchanged()` says the target moved on."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    handle, temp = tempfile.mkstemp(dir=path.parent, prefix=".%s." % path.name, suffix=".tmp")
    try:
        with os.fdopen(handle, "wb") as fh:
            fh.write(text.encode("utf-8"))
            fh.flush()
            os.fsync(fh.fileno())
        for attempt in range(attempts):
            if unchanged is not None and not unchanged():
                return False
            try:
                os.replace(temp, path)
                return True
            except PermissionError:
                # Windows refuses the rename while an editor or scanner holds the target.
                if attempt == attempts - 1:
                    raise
                time.sleep(0.1 * (attempt + 1))
        return False
    finally:
        if os.path.exists(temp):
            os.unlink(temp)


def _valid_item(item):
    if not isinstance(item, dict):
        return False
    ident = item.get("id")
    if isinstance(ident, bool) or not isinstance(ident, int) or ident < 1:
        return False
    if not all(isinstance(item.get(k), str) for k in ("text", "priority")):
        return False
    if "due" not in item or (item["due"] is not None and not isinstance(item["due"], str)):
        return False
    if item.get("state") not in ("open", "done", "dropped"):
        return False
    for key in ("hand_rev", "shown_rev", "closed_rev"):
        if key in item and (isinstance(item[key], bool) or not isinstance(item[key], int) or item[key] < 0):
            return False
    if "check" not in item:
        return True
    check = item["check"]
    if not isinstance(check, dict) or not isinstance(check.get("path"), str) or not check["path"].strip():
        return False
    return "pattern" not in check or isinstance(check["pattern"], str)


def load_store(path):
    text = read_text(path)
    if text is None:
        return {"version": 1, "revision": 0, "next_id": 1, "items": []}
    try:
        store = json.loads(text)
        version = store["version"]
        if isinstance(version, bool) or version != 1 or not isinstance(store["items"], list):
            raise ValueError
        for key, minimum in (("revision", 0), ("next_id", 1), ("rendered_rev", 0)):
            if key in store and (isinstance(store[key], bool) or not isinstance(store[key], int) or store[key] < minimum):
                raise ValueError
        for key in ("revision", "next_id"):
            if key not in store:
                raise ValueError
        ids = set()
        for item in store["items"]:
            if not _valid_item(item) or item["id"] in ids or item["id"] >= store["next_id"]:
                raise ValueError
            ids.add(item["id"])
    except (ValueError, KeyError, TypeError):
        raise InboxError("%s is not a version 1 inbox store; nothing was changed" % path) from None
    return store


def valid_date(value):
    try:
        return datetime.date.fromisoformat(value).isoformat() == value
    except ValueError:
        return False


def parse_body(body, config):
    """Split `!priority text due:DATE` into its three parts."""
    text = body.strip()
    priority, due = config["items"]["default_priority"], None
    head, _, rest = text.partition(" ")
    if head.startswith("!") and head[1:] in config["items"]["priorities"]:
        priority, text = head[1:], rest.strip()
    found = DUE.search(text)
    if found and valid_date(found.group(1)):
        due, text = found.group(1), text[: found.start()].strip()
    return text, priority, due


def format_body(text, priority, due):
    return "!%s %s%s" % (priority, text, " due:%s" % due if due else "")


def new_item(store, text, priority, due, check=None):
    today = datetime.date.today().isoformat()
    item = {"id": store["next_id"], "text": text, "priority": priority, "due": due, "created": today, "state": "open"}
    if check:
        item["check"] = check
    store["next_id"] += 1
    store["items"].append(item)
    return item


def close_item(store, item, state, by):
    item.update(state=state, closed=datetime.date.today().isoformat(), closed_by=by)
    # The first rendered revision without the item; older copies of the file are stale.
    item["closed_rev"] = store["revision"] + 1


def reopen_item(item):
    item["state"] = "open"
    # shown_rev is reassigned by the next render; an old fence would let a stale file drop the item.
    for key in ("closed", "closed_by", "closed_rev", "shown_rev"):
        item.pop(key, None)


def import_edits(store, markdown, config):
    """Apply the owner's ticks, edits, deletions and new lines to `store`. Returns warnings."""
    if markdown is None or not markdown.strip():
        return []
    lines = markdown.split("\n")
    revision = next((int(m.group(1)) for m in map(HEADER.match, lines) if m), None)
    if revision is not None:
        # The file may be newer than a missing or older store; fences must use the real base.
        store["revision"] = max(store["revision"], revision)
    # Markers already in the file are taken ids, even when the store lags behind it.
    marked = [int(m.group(1)) for m in map(MARKER.search, lines) if m]
    if marked:
        store["next_id"] = max(store["next_id"], max(marked) + 1)
    known = {item["id"]: item for item in store["items"]}
    # Lines already imported by a run that stopped before rewriting the file.
    flushed = max(revision or 0, store.get("rendered_rev", 0))
    pending = [i for i in known.values() if i.get("hand_rev", 0) > flushed]
    seen = set()

    for line in lines:
        if line.strip() in ("", "# %s" % config["markdown"]["title"]) or HEADER.match(line):
            continue
        marker = MARKER.search(line)
        rest = MARKER.sub("", line).rstrip()
        bullet = BULLET.match(rest)
        ticked = bullet.group(1) in ("x", "X")
        text, priority, due = parse_body(rest[bullet.end() :], config)
        ident = int(marker.group(1)) if marker else None
        item = known.get(ident)
        if item is not None and ident not in seen:
            seen.add(ident)
            if item["state"] == "open":
                if text:
                    item.update(text=text, priority=priority, due=due)
                if ticked:
                    close_item(store, item, "done", "owner")
            elif not ticked and revision is not None:
                if item.get("closed_by") == "owner" or revision >= item.get("closed_rev", 0):
                    reopen_item(item)
                    if text:
                        item.update(text=text, priority=priority, due=due)
        elif text:
            same = next((i for i in pending if (i["text"], i["priority"], i["due"]) == (text, priority, due)), None)
            if same is not None:
                pending.remove(same)
                seen.add(same["id"])
                if ticked and same["state"] == "open":
                    close_item(store, same, "done", "owner")
                continue
            item = new_item(store, text, priority, due)
            item["hand_rev"] = store["revision"] + 1
            seen.add(item["id"])
            if ticked:
                close_item(store, item, "done", "owner")

    if revision is None:
        return ["the header line is missing: no deletion was imported"]
    removed = [
        item
        for ident, item in known.items()
        if ident not in seen and item["state"] == "open" and 0 < item.get("shown_rev", 0) <= revision
    ]
    limit = config["sync"]["max_removed_lines"]
    if len(removed) > limit:
        return ["%d lines disappeared at once (limit %d): nothing was dropped" % (len(removed), limit)]
    for item in removed:
        close_item(store, item, "dropped", "owner")
    return []


def open_items(store, config):
    rank = {name: index for index, name in enumerate(config["items"]["priorities"])}
    items = [i for i in store["items"] if i["state"] == "open"]
    return sorted(items, key=lambda i: (rank.get(i["priority"], len(rank)), i["due"] or "9999", i["id"]))


def render_markdown(store, revision, config):
    lines = ["# %s <!-- inbox-rev:%d -->" % (config["markdown"]["title"], revision), ""]
    for item in open_items(store, config):
        body = format_body(item["text"], item["priority"], item["due"])
        lines.append("- [ ] %s <!-- inbox:%d -->" % (body, item["id"]))
    return "\n".join(lines).rstrip("\n") + "\n"


def sync(config, operation=None):
    """Under the lock: import the file's edits, run `operation`, save the store, render the file."""
    paths, attempts = config["paths"], config["sync"]["write_attempts"]
    with locked(config):
        result = None
        for _ in range(attempts):
            store = load_store(paths["store"])
            before = copy.deepcopy(store)
            markdown = read_text(paths["markdown"])
            warnings = import_edits(store, markdown, config)
            if operation:
                result = operation(store)

            revision = store["revision"]
            rendered = render_markdown(store, revision, config)
            stale = rendered != markdown or store != before
            if stale:
                header = HEADER.match((markdown or "").split("\n")[0])
                revision = max(revision, int(header.group(1)) if header else 0) + 1
                rendered = render_markdown(store, revision, config)
                store["revision"] = revision
            for item in open_items(store, config):
                item.setdefault("shown_rev", revision)

            # Store first: an item not yet in the file carries a newer revision than the file.
            if store != before:
                write_atomic(paths["store"], json.dumps(store, indent=2, ensure_ascii=False) + "\n", attempts)
            # The saved store already holds the operation; a retry only imports and renders.
            operation = None
            unchanged = lambda: read_text(paths["markdown"]) == markdown
            if not stale or write_atomic(paths["markdown"], rendered, attempts, unchanged):
                if store.get("rendered_rev") != revision:
                    store["rendered_rev"] = revision
                    write_atomic(paths["store"], json.dumps(store, indent=2, ensure_ascii=False) + "\n", attempts)
                return result, warnings
        raise InboxError("%s kept changing while being rendered; run again" % paths["markdown"])


def snapshot(config):
    """The store as the next sync would see it, without writing store or file."""
    with locked(config):
        store = load_store(config["paths"]["store"])
        markdown = read_text(config["paths"]["markdown"])
    return store, import_edits(store, markdown, config)


def one_line(text):
    """`text` without control, invisible formatting or surrogate characters, on a single line."""
    kept = []
    for char in text:
        category = unicodedata.category(char)
        if category in ("Cc", "Zl", "Zp"):
            kept.append(" ")
        elif category not in ("Cf", "Cs"):
            kept.append(char)
    return " ".join("".join(kept).split())


def handoff_lines(store, config, today):
    """One line of counts, then the urgent, overdue and due-soon items, within the configured limits."""
    settings = config["handoff"]
    urgent = config["items"]["priorities"][0]
    items = open_items(store, config)
    groups = {"urgent": [], "overdue": [], "soon": []}
    overdue = soon = 0
    for item in items:
        due, label = item["due"], item["priority"]
        days = (datetime.date.fromisoformat(due) - today).days if due and valid_date(due) else None
        late = days is not None and days < 0
        near = days is not None and 0 <= days <= settings["due_soon_days"]
        overdue += late
        soon += near
        if days is not None:
            label += ", %s %s" % ("overdue" if late else "due", due)
        group = "urgent" if item["priority"] == urgent else "overdue" if late else "soon" if near else None
        if group:
            groups[group].append("- #%d %s: %s" % (item["id"], label, item["text"]))
    selected = groups["urgent"] + groups["overdue"] + groups["soon"]
    shown = selected[: settings["max_lines"] - 1]

    summary = "Owner inbox: %d open, %d overdue, %d due soon" % (len(items), overdue, soon)
    if len(shown) < len(selected):
        summary += ", listing %d of %d" % (len(shown), len(selected))
    counts = Counter(item["priority"] for item in items)
    if counts:
        summary += "; " + ", ".join("%s %d" % pair for pair in counts.items())
    limit = settings["max_line_chars"]
    lines = [one_line(line) for line in [summary] + shown]
    return [line if len(line) <= limit else line[: limit - 3].rstrip() + "..." for line in lines]


def print_handoff(config_path, overrides):
    try:
        config = load_config(config_path, overrides)
        # Checked before the lock, which would create the folder of an inbox that does not exist.
        if not any(config["paths"][key].exists() for key in ("store", "markdown")):
            raise InboxError("no inbox at %s" % config["paths"]["store"])
        store, warnings = snapshot(config)
        lines = handoff_lines(store, config, datetime.date.today())
    except Exception as error:  # no inbox problem may fail the handoff that includes the block
        reason = one_line(str(error)) or type(error).__name__
        print("inbox: handoff block unavailable: %s" % reason, file=sys.stderr)
        return 0
    print("\n".join(lines))
    for warning in warnings:
        print("inbox: warning: %s" % warning, file=sys.stderr)
    return 0


def add(config, text, priority=None, due=None, check_path=None, pattern=None):
    priority = priority or config["items"]["default_priority"]
    text = text.strip()
    if priority not in config["items"]["priorities"]:
        raise InboxError("unknown priority: %s" % priority)
    if due and not valid_date(due):
        raise InboxError("due must be YYYY-MM-DD: %s" % due)
    survives = parse_body(format_body(text, priority, due), config) == (text, priority, due)
    if len(text.splitlines()) != 1 or "<!--" in text or not survives:
        raise InboxError("text must be one line, without '<!--' and without a trailing due:DATE")
    check = None
    if check_path is not None and not check_path.strip():
        raise InboxError("--check-path must not be empty")
    if check_path is not None and denied(os.path.abspath(os.path.expanduser(check_path)), config):
        raise InboxError("refusing to check a credential-like file")
    if pattern is not None and check_path is None:
        raise InboxError("--check-pattern needs --check-path")
    if check_path is not None:
        check = {"path": os.path.abspath(os.path.expanduser(check_path))}
        if pattern is not None:
            try:
                re.compile(pattern)
            except re.error as error:
                raise InboxError("invalid pattern: %s" % error) from None
            check["pattern"] = pattern
    return sync(config, lambda store: new_item(store, text, priority, due, check)["id"])


def finish(config, ident, state):
    def operation(store):
        item = next((i for i in store["items"] if i["id"] == ident), None)
        if item is None or item["state"] != "open":
            raise InboxError("no open item with id %d" % ident)
        close_item(store, item, state, "command")

    return sync(config, operation)


def denied(path, config):
    pattern = re.compile(config["check"]["denied_path_pattern"], re.I)
    return bool(pattern.search(path) or pattern.search(os.path.realpath(path)))


def passes(check, config):
    path = check["path"]
    if denied(path, config):
        return False
    if "pattern" not in check:
        return os.path.exists(path)
    if not os.path.isfile(path):
        return False
    try:
        with open(path, "rb") as fh:
            data = fh.read(config["check"]["max_file_bytes"])
        content = data.decode("utf-8-sig", errors="replace").replace("\r\n", "\n")
        return re.search(check["pattern"], content, re.M) is not None
    except (OSError, re.error):
        return False


def run_checks(config):
    """Evaluate item checks outside the lock, then close the ones that passed."""
    store, _ = snapshot(config)
    checked = [i for i in open_items(store, config) if i.get("check")]
    passed = {i["id"]: i["check"] for i in checked if passes(i["check"], config)}

    def operation(current):
        closed = []
        for item in current["items"]:
            if item["state"] == "open" and item["id"] in passed and item.get("check") == passed[item["id"]]:
                close_item(current, item, "done", "check")
                closed.append(item["id"])
        return closed

    return sync(config, operation)


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--config", type=Path, default=CONFIG)
    for name in ("store", "markdown", "lock"):
        parser.add_argument("--" + name, type=Path)
    commands = parser.add_subparsers(dest="command", required=True)
    adding = commands.add_parser("add")
    adding.add_argument("text")
    adding.add_argument("--priority")
    adding.add_argument("--due")
    adding.add_argument("--check-path")
    adding.add_argument("--check-pattern")
    for name in ("done", "drop"):
        commands.add_parser(name).add_argument("id", type=int)
    listing = commands.add_parser("list")
    listing.add_argument("--all", action="store_true")
    listing.add_argument("--json", action="store_true")
    commands.add_parser("render")
    commands.add_parser("check")
    commands.add_parser("handoff", help="print a short read-only summary for a session handoff")
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")
    overrides = {k: getattr(args, k) for k in ("store", "markdown", "lock")}
    if args.command == "handoff":
        return print_handoff(args.config, overrides)
    try:
        config = load_config(args.config, overrides)
        if args.command == "add":
            ident, warnings = add(config, args.text, args.priority, args.due, args.check_path, args.check_pattern)
            print("added %d" % ident)
        elif args.command in ("done", "drop"):
            _, warnings = finish(config, args.id, "done" if args.command == "done" else "dropped")
            print("%s %d" % (args.command, args.id))
        elif args.command == "list":
            store, warnings = snapshot(config)
            items = store["items"] if args.all else open_items(store, config)
            if args.json:
                print(json.dumps(items, indent=2))
            else:
                for item in items:
                    body = format_body(item["text"], item["priority"], item["due"])
                    print("%d %s %s" % (item["id"], item["state"], body))
        elif args.command == "render":
            _, warnings = sync(config)
            print("rendered %s" % config["paths"]["markdown"])
        else:
            closed, warnings = run_checks(config)
            print("closed %d" % len(closed))
    except (InboxError, OSError) as error:
        print("inbox: %s" % error, file=sys.stderr)
        return 1
    for warning in warnings:
        print("inbox: warning: %s" % warning, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
