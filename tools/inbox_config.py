"""Validation of the inbox parameters and derivation of the file paths."""

import os
import re
from pathlib import Path

import inbox_windows
from inbox_store import InboxError

TOAST_MODES = ("off", "urgent", "all")


def _positive_int(value, name, minimum, maximum=None):
    if isinstance(value, bool) or not isinstance(value, int) or value < minimum:
        raise InboxError("%s must be an integer of at least %d" % (name, minimum))
    if maximum is not None and value > maximum:
        raise InboxError("%s must be at most %d" % (name, maximum))


def checked_config(config, overrides):
    for key, value in (overrides or {}).items():
        if value is not None:
            config["paths"][key] = str(value)
    names = ("store", "markdown", "lock")
    if not all(isinstance(config["paths"].get(k), str) and config["paths"][k].strip() for k in names):
        raise InboxError("paths.store, paths.markdown and paths.lock must be non-empty strings")
    paths = {k: Path(os.path.realpath(os.path.expanduser(config["paths"][k]))) for k in names}
    # Derived from the store, so an inbox elsewhere never shares the record of the default one.
    for key, suffix in (("notified", ".notified"), ("notify_lock", ".notify-lock"), ("counts", ".counts")):
        paths[key] = paths["store"].with_name(paths["store"].name + suffix)
    if len({os.path.normcase(p) for p in paths.values()}) != len(paths):
        raise InboxError("store, markdown, lock, counts and the notification files must be different files")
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
    _positive_int(config["handoff"]["max_lines"], "handoff.max_lines", 1, 8)
    _positive_int(config["handoff"]["max_line_chars"], "handoff.max_line_chars", 20)
    _positive_int(config["handoff"]["due_soon_days"], "handoff.due_soon_days", 0, 1000000)
    _positive_int(config["counts"]["recent_days"], "counts.recent_days", 1, 3650)
    notify = config["notify"]
    if notify["toast"] not in TOAST_MODES:
        raise InboxError("notify.toast must be one of: %s" % ", ".join(TOAST_MODES))
    # The upper bounds keep the worst case under the 5 KB that Windows accepts per notification.
    _positive_int(notify["earliest_hour"], "notify.earliest_hour", 0, 23)
    _positive_int(notify["max_items"], "notify.max_items", 1, 4)
    _positive_int(notify["max_text_chars"], "notify.max_text_chars", 20, 160)
    _positive_int(notify["timeout_seconds"], "notify.timeout_seconds", 1, 300)
    schedule = config["schedule"]
    name = schedule["task_name"]
    if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9._-]([A-Za-z0-9 ._-]{0,98}[A-Za-z0-9._-])?", name):
        raise InboxError("schedule.task_name must be 1 to 100 letters, digits, spaces, dots, dashes or underscores")
    _positive_int(schedule["interval_minutes"], "schedule.interval_minutes", 1, 1439)
    _positive_int(schedule["time_limit_minutes"], "schedule.time_limit_minutes", 1, 1439)
    command = config["check"]["gh_command"]
    if not isinstance(command, list) or not command or not all(isinstance(part, str) and part for part in command):
        raise InboxError("check.gh_command must be a list of the program and its leading arguments")
    _positive_int(config["check"]["gh_timeout_seconds"], "check.gh_timeout_seconds", 1, 120)
    if config["check"]["registry_view"] not in inbox_windows.VIEWS:
        raise InboxError("check.registry_view must be one of: %s" % ", ".join(inbox_windows.VIEWS))
    _positive_int(config["check"]["feature_timeout_seconds"], "check.feature_timeout_seconds", 1, 300)
    re.compile(config["check"]["denied_path_pattern"], re.I)
    return config
