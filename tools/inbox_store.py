"""File access of the inbox: writer lock, atomic writes and the validated JSON store."""

import contextlib
import json
import os
import tempfile
import time

import inbox_github
import inbox_windows


class InboxError(Exception):
    pass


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
    if isinstance(check, dict) and "github" in check:
        return inbox_github.stored(check)
    if isinstance(check, dict) and ("registry" in check or "feature" in check):
        return inbox_windows.stored(check)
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
