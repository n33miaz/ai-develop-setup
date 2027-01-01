"""Single-writer owner inbox: a JSON store and the markdown task list rendered from it.

Commands, file format, sync rules and parameters: `docs/inbox.md` and `defaults/inbox.toml`.
Exit code 0 on success, 1 on a refused or failed operation, 2 on usage errors.
`handoff` exits 0 even when the inbox is unavailable.
"""

import argparse
import copy
import datetime
import json
import os
import re
import subprocess
import sys
import tomllib
import unicodedata
from collections import Counter
from pathlib import Path

import inbox_github
import inbox_schedule
import inbox_windows
from inbox_config import checked_config
from inbox_store import InboxError, load_store, locked, read_text, write_atomic

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "defaults" / "inbox.toml"

MARKER = re.compile(r"\s*<!--\s*inbox:(\d+)\s*-->")
HEADER = re.compile(r"^#\s.*<!--\s*inbox-rev:(\d+)\s*-->\s*$")
BULLET = re.compile(r"^\s*(?:(?:[-*+]|\d{1,3}[.)])(?:\s+|$))?(?:\[([ xX])\](?:\s+|$))?")
# `urn:ads:common:id:1`: a priority name leaves the inbox only as an identifier.
PUBLIC_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._:-]{0,63}")
DUE = re.compile(r"(?:^|\s)due:(\d{4}-\d{2}-\d{2})$")

# The only variables the sender gets; an inherited PSModulePath would load PowerShell 7 modules.
TOAST_ENV = ("SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA")
TOAST_SHOW = "$notifier.Show([Windows.UI.Notifications.ToastNotification]::new($xml))"
# Constant source: the item text arrives as JSON on standard input and only becomes XML text nodes.
TOAST_SCRIPT = """
$ErrorActionPreference = 'Stop'
try {
    $data = [Console]::In.ReadToEnd() | ConvertFrom-Json
    $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
    $null = [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType = WindowsRuntime]
    $xml = [Windows.Data.Xml.Dom.XmlDocument]::new()
    $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text/><text/></binding></visual></toast>')
    $nodes = $xml.GetElementsByTagName('text')
    $null = $nodes.Item(0).AppendChild($xml.CreateTextNode([string]$data.title))
    $null = $nodes.Item(1).AppendChild($xml.CreateTextNode([string]$data.body))
    $app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe'
    $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app)
    # Windows cannot report the setting before the first notification of an application.
    try { $setting = [string]$notifier.Setting } catch { $setting = 'Enabled' }
    if ($setting -ne 'Enabled') { throw ('notifications are off in Windows: ' + $setting) }
    %s
} catch {
    $detail = [Text.Encoding]::UTF8.GetBytes($_.Exception.Message)
    [Console]::OpenStandardError().Write($detail, 0, $detail.Length)
    exit 1
}
""" % TOAST_SHOW


class SentNotRecorded(InboxError):
    """The notification went out but its day could not be recorded."""


def load_config(path=CONFIG, overrides=None):
    try:
        with open(path, "rb") as fh:
            config = tomllib.load(fh)
        # A custom config written before these sections existed keeps working.
        with open(CONFIG, "rb") as fh:
            defaults = tomllib.load(fh)
        for section in ("handoff", "counts", "notify", "schedule", "check"):
            config[section] = {**defaults[section], **config.get(section, {})}
        return checked_config(config, overrides)
    except (tomllib.TOMLDecodeError, KeyError, TypeError, AttributeError, re.error) as error:
        raise InboxError("invalid inbox config %s: %s" % (path, error)) from None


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


def existing_snapshot(config):
    # Checked before the lock, which would create the folder of an inbox that does not exist.
    if not any(config["paths"][key].exists() for key in ("store", "markdown")):
        raise InboxError("no inbox at %s" % config["paths"]["store"])
    return snapshot(config)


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


def capped(line, limit):
    return line if len(line) <= limit else line[: limit - 3].rstrip() + "..."


def days_until(value, today):
    """Days from `today` to an ISO date, negative in the past, or None when it is not a date."""
    if not isinstance(value, str) or not valid_date(value):
        return None
    return (datetime.date.fromisoformat(value) - today).days


def handoff_lines(store, config, today):
    """One line of counts, then the urgent, overdue and due-soon items, within the configured limits."""
    settings = config["handoff"]
    urgent = config["items"]["priorities"][0]
    items = open_items(store, config)
    groups = {"urgent": [], "overdue": [], "soon": []}
    overdue = soon = 0
    for item in items:
        due, label = item["due"], item["priority"]
        days = days_until(due, today)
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
    return [capped(one_line(line), settings["max_line_chars"]) for line in [summary] + shown]


def print_handoff(config_path, overrides):
    try:
        config = load_config(config_path, overrides)
        store, warnings = existing_snapshot(config)
        lines = handoff_lines(store, config, datetime.date.today())
    except Exception as error:  # no inbox problem may fail the handoff that includes the block
        reason = one_line(str(error)) or type(error).__name__
        print("inbox: handoff block unavailable: %s" % reason, file=sys.stderr)
        return 0
    print("\n".join(lines))
    for warning in warnings:
        print("inbox: warning: %s" % warning, file=sys.stderr)
    return 0


def inbox_counts(store, config, now):
    """The `urn:ads:record:inbox-counts:1` record: numbers and priority names, never item text."""
    soon, recent = config["handoff"]["due_soon_days"], config["counts"]["recent_days"]
    names = list(dict.fromkeys(config["items"]["priorities"]))
    if len(names) > 64 or not all(PUBLIC_NAME.fullmatch(name) for name in names):
        raise InboxError("the counts need at most 64 priorities named with letters, digits, dots, dashes, _ or :")
    items = open_items(store, config)
    priorities = Counter(item["priority"] for item in items)
    due = [days for days in (days_until(item["due"], now.date()) for item in items) if days is not None]
    ages = Counter()
    for item in items:
        days = days_until(item.get("created"), now.date())
        # A date ahead of the clock counts as today.
        ages["undated" if days is None else "today" if days >= 0 else "recent" if -days <= recent else "older"] += 1
    return {
        "version": 1,
        "counted_at": now.astimezone(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "open": len(items),
        "by_priority": [{"priority": name, "count": priorities[name]} for name in names],
        "other_priority": sum(count for name, count in priorities.items() if name not in names),
        "overdue": sum(days < 0 for days in due),
        "due_soon": sum(0 <= days <= soon for days in due),
        "due_soon_days": soon,
        "by_age": {name: ages[name] for name in ("today", "recent", "older", "undated")},
        "recent_days": recent,
    }


def _holds_counts(path):
    """Whether `path` is free or holds a counts record: the name can be a file of another inbox."""
    try:
        record = json.loads(path.read_bytes())
    except FileNotFoundError:
        return True
    except ValueError:
        return False
    return isinstance(record, dict) and {"counted_at", "by_age"} <= record.keys()


def publish_counts(config, clock=lambda: datetime.datetime.now().astimezone()):
    """Write the counts the dashboard shows; without a readable inbox, remove them instead."""
    paths = config["paths"]
    if not any(paths[key].exists() for key in ("store", "markdown", "counts")):
        return
    with locked(config):
        if not _holds_counts(paths["counts"]):
            raise InboxError("%s is not a counts file; it was left untouched" % paths["counts"])
        if not any(paths[key].exists() for key in ("store", "markdown")):
            paths["counts"].unlink(missing_ok=True)
            return
        try:
            store = load_store(paths["store"])
            import_edits(store, read_text(paths["markdown"]), config)
            record = json.dumps(inbox_counts(store, config, clock()), indent=2) + "\n"
            write_atomic(paths["counts"], record, config["sync"]["write_attempts"])
        except (InboxError, OSError):
            paths["counts"].unlink(missing_ok=True)
            raise


def try_publish_counts(config):
    """Publish after a command that already took effect: a failure here is only reported."""
    try:
        publish_counts(config)
    except (InboxError, OSError) as error:
        print("inbox: dashboard counts not updated: %s" % one_line(str(error)), file=sys.stderr)
        return 1
    return 0


def toast_supported():
    return sys.platform == "win32"


def toast_content(store, config):
    """Title and body for the items the `toast` mode covers, or None when there are none."""
    settings, urgent = config["notify"], config["items"]["priorities"][0]
    items = open_items(store, config)
    pressing = [item for item in items if item["priority"] == urgent]
    selected = items if settings["toast"] == "all" else pressing
    if not selected:
        return None
    title = "%s: %d %s, %d open" % (config["markdown"]["title"], len(pressing), urgent, len(items))
    lines = [title] + ["#%d %s" % (item["id"], item["text"]) for item in selected[: settings["max_items"]]]
    # U+FFFE and U+FFFF are not valid XML characters.
    lines = [capped(one_line(re.sub("[\ufffe\uffff]", "", line)), settings["max_text_chars"]) for line in lines]
    return lines[0], "\n".join(lines[1:])


def send_toast(title, body, timeout):
    """Show one notification through a windowless Windows PowerShell 5.1; raise InboxError on failure."""
    root = os.environ.get("SYSTEMROOT", "C:\\Windows")
    program = os.path.join(root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    try:
        result = subprocess.run(
            [program, "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", TOAST_SCRIPT],
            input=json.dumps({"title": title, "body": body}).encode("ascii"),
            capture_output=True,
            timeout=timeout,
            env={key: os.environ[key] for key in TOAST_ENV if key in os.environ},
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000),
        )
    except subprocess.TimeoutExpired:
        raise InboxError("the notification sender took more than %d s" % timeout) from None
    except OSError as error:
        raise InboxError("the notification sender did not start: %s" % error) from None
    if result.returncode != 0:
        detail = capped(one_line(result.stderr.decode("utf-8", errors="replace")), 200)
        raise InboxError("the notification sender failed with code %d: %s" % (result.returncode, detail))


def notify(config, clock):
    """Send at most one notification a day. Returns what happened and the import warnings."""
    settings, record, now = config["notify"], config["paths"]["notified"], clock()
    if settings["toast"] == "off":
        return "nothing sent: notify.toast is off", []
    if now.hour < settings["earliest_hour"]:
        return "nothing sent: before %d:00" % settings["earliest_hour"], []
    store, warnings = existing_snapshot(config)
    content = toast_content(store, config)
    if content is None:
        return "nothing sent: no open item to notify", warnings
    # A lock of its own: a slow sender must not hold up the inbox writers.
    with locked(dict(config, paths=dict(config["paths"], lock=config["paths"]["notify_lock"]))):
        # The wait for the lock can cross midnight: a record of either day counts.
        days = {moment.date().isoformat().encode("ascii") for moment in (now, clock())}
        if record.exists() and record.read_bytes().strip() in days:
            return "nothing sent: already notified today", warnings
        # Proves the record can be written; otherwise every run of the day would notify again.
        try:
            write_atomic(record, "", config["sync"]["write_attempts"])
        except OSError as error:
            raise InboxError("cannot write the record %s: %s" % (record, error)) from None
        send_toast(*content, settings["timeout_seconds"])
        try:
            write_atomic(record, clock().date().isoformat() + "\n", config["sync"]["write_attempts"])
        except OSError as error:
            message = "notification sent, but the day was not recorded and a later run may repeat it: %s: %s"
            raise SentNotRecorded(message % (record, error)) from None
    return "sent", warnings


def print_notify(config_path, overrides):
    if not toast_supported():
        print("notify: nothing sent: notifications are only available on Windows")
        return 0
    try:
        outcome, warnings = notify(load_config(config_path, overrides), datetime.datetime.now)
    except SentNotRecorded as error:
        print("inbox: %s" % one_line(str(error)), file=sys.stderr)
        return 1
    except Exception as error:  # a scheduled run reports any inbox problem in one line
        reason = one_line(str(error)) or type(error).__name__
        print("inbox: notification not sent: %s" % reason, file=sys.stderr)
        return 1
    print("notify: %s" % outcome)
    for warning in warnings:
        print("inbox: warning: %s" % warning, file=sys.stderr)
    return 0


def add(config, text, priority=None, due=None, check_path=None, pattern=None, github=None, registry=None, feature=None):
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
    builders = ((github, inbox_github.build), (registry, inbox_windows.registry), (feature, inbox_windows.feature))
    for given, build in builders:
        if given is None:
            continue
        if check is not None:
            raise InboxError("an item takes only one check")
        try:
            check = build(*given)
        except inbox_github.CheckError as error:
            raise InboxError(str(error)) from None
    if registry is not None and denied_value(check, config):
        raise InboxError("refusing to check a credential-like registry value")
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


def denied_value(check, config):
    """Matched as text: `denied` would also resolve the name as a file path."""
    name = "%s\\%s" % (check["registry"], check["value"])
    return re.search(config["check"]["denied_path_pattern"], name, re.I) is not None


def passes(check, config):
    if "github" in check:
        return inbox_github.passes(check, config["check"])
    if "feature" in check:
        return inbox_windows.feature_passes(check, config["check"])
    if "registry" in check:
        if denied_value(check, config):
            return False
        return inbox_windows.registry_passes(check, config["check"])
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
    """Evaluate item checks outside the lock, then close the ones that passed.

    Returns the closed ids, the warnings and how many checks could not be evaluated.
    """
    store, _ = snapshot(config)
    passed, failures = {}, []
    for item in (i for i in open_items(store, config) if i.get("check")):
        try:
            if passes(item["check"], config):
                passed[item["id"]] = item["check"]
        except inbox_github.CheckError as error:
            failures.append("check of item %d failed: %s" % (item["id"], capped(one_line(str(error)), 200)))

    def operation(current):
        closed = []
        for item in current["items"]:
            if item["state"] == "open" and item["id"] in passed and item.get("check") == passed[item["id"]]:
                close_item(current, item, "done", "check")
                closed.append(item["id"])
        return closed

    closed, warnings = sync(config, operation)
    return closed, failures + warnings, len(failures)


def print_scheduled(config_path, overrides):
    """What the scheduled task runs: the checks, then the daily notification."""
    code, config = 0, None
    try:
        config = load_config(config_path, overrides)
        # An unused inbox is not created by a run nobody is watching.
        if not any(config["paths"][key].exists() for key in ("store", "markdown")):
            print("scheduled: no inbox yet")
            return try_publish_counts(config)
        closed, warnings, failed = run_checks(config)
        code = 1 if failed else 0
        print("closed %d" % len(closed))
        for warning in warnings:
            print("inbox: warning: %s" % warning, file=sys.stderr)
    except Exception as error:  # a failed check run must not cost the notification
        print("inbox: checks failed: %s" % (one_line(str(error)) or type(error).__name__), file=sys.stderr)
        code = 1
    if config is not None:
        code = max(code, try_publish_counts(config))
    return max(code, print_notify(config_path, overrides))


def task_arguments(config_path, overrides):
    """The command line of the scheduled run, with every path absolute."""
    arguments = [str(Path(__file__).resolve())]
    if Path(config_path).resolve() != CONFIG:
        arguments += ["--config", str(Path(config_path).resolve())]
    for key, value in overrides.items():
        if value is not None:
            arguments += ["--" + key, os.path.realpath(os.path.expanduser(value))]
    return arguments + ["scheduled"]


def schedule(config_path, overrides, action, confirmed):
    if not inbox_schedule.supported():
        raise InboxError("the scheduled task is only available on Windows")
    config = load_config(config_path, overrides)
    folder = config["paths"]["store"].parent
    if action == "register":
        inbox_schedule.register(config["schedule"], task_arguments(config_path, overrides), folder, confirmed)
    else:
        inbox_schedule.remove(config["schedule"], folder, confirmed)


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
    adding.add_argument("--check-pr-merged", metavar="OWNER/NAME#NUMBER")
    adding.add_argument("--check-issue-closed", metavar="OWNER/NAME#NUMBER")
    adding.add_argument("--check-label", nargs=2, metavar=("OWNER/NAME#NUMBER", "LABEL"))
    adding.add_argument("--check-milestone-closed", metavar="OWNER/NAME#NUMBER")
    adding.add_argument("--check-registry-key", metavar="HIVE\\KEY")
    adding.add_argument("--check-registry-value", metavar="NAME")
    adding.add_argument("--check-registry-data", metavar="DATA")
    adding.add_argument("--check-feature", metavar="NAME")
    for name in ("done", "drop"):
        commands.add_parser(name).add_argument("id", type=int)
    listing = commands.add_parser("list")
    listing.add_argument("--all", action="store_true")
    listing.add_argument("--json", action="store_true")
    commands.add_parser("render")
    commands.add_parser("check")
    commands.add_parser("handoff", help="print a short read-only summary for a session handoff")
    commands.add_parser("notify", help="show at most one Windows notification a day about open items")
    commands.add_parser("scheduled", help="run the checks and the notification; what the task runs")
    scheduling = commands.add_parser("schedule", help="register or remove the Windows task, only with --yes")
    scheduling.add_argument("action", choices=("register", "remove"))
    consent = scheduling.add_mutually_exclusive_group()
    consent.add_argument("--dry-run", action="store_true", help="print the change and apply nothing (default)")
    consent.add_argument("--yes", action="store_true", help="confirm and apply the printed change")
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")
    overrides = {k: getattr(args, k) for k in ("store", "markdown", "lock")}
    if args.command == "handoff":
        return print_handoff(args.config, overrides)
    if args.command == "notify":
        return print_notify(args.config, overrides)
    if args.command == "scheduled":
        return print_scheduled(args.config, overrides)
    if args.command == "schedule":
        try:
            schedule(args.config, overrides, args.action, args.yes)
        except (InboxError, inbox_schedule.ScheduleError, OSError) as error:
            print("inbox: %s" % error, file=sys.stderr)
            return 1
        return 0
    config, code = None, 0
    try:
        config = load_config(args.config, overrides)
        if args.command == "add":
            given = [
                ("pr_merged", args.check_pr_merged),
                ("issue_closed", args.check_issue_closed),
                ("milestone_closed", args.check_milestone_closed),
            ]
            github = [pair for pair in given if pair[1] is not None]
            if args.check_label is not None:
                github.append(("label", *args.check_label))
            if len(github) > 1:
                raise InboxError("an item takes only one check")
            registry = (args.check_registry_key, args.check_registry_value, args.check_registry_data)
            if registry == (None, None, None):
                registry = None
            elif None in registry[:2]:
                raise InboxError("a registry check needs --check-registry-key and --check-registry-value")
            ident, warnings = add(
                config,
                args.text,
                args.priority,
                args.due,
                args.check_path,
                args.check_pattern,
                github=github[0] if github else None,
                registry=registry,
                feature=None if args.check_feature is None else (args.check_feature,),
            )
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
            closed, warnings, failed = run_checks(config)
            code = 1 if failed else 0
            print("closed %d" % len(closed))
    except (InboxError, OSError) as error:
        print("inbox: %s" % error, file=sys.stderr)
        return 1
    finally:
        # Also after a failure: counts of an inbox that no longer reads must not stay on the dashboard.
        if config is not None and args.command != "list":
            try_publish_counts(config)
    for warning in warnings:
        print("inbox: warning: %s" % warning, file=sys.stderr)
    return code


if __name__ == "__main__":
    sys.exit(main())
