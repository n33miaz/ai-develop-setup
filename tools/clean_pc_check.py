"""Clean-PC checks: snapshot a fake user profile, then verify an uninstall left it untouched.

Read-only: nothing here deletes or moves a file.

    clean_pc_check.py snapshot --base DIR --product REL [--product REL ...] --out FILE
    clean_pc_check.py health --control-dir DIR [--timeout SECONDS]
    clean_pc_check.py verify --base DIR --product REL [--product REL ...] --snapshot FILE
"""

import argparse
import hashlib
import json
import os
import sys
import time
from pathlib import Path


def product_prefixes(base, products):
    """Resolve product folders (relative to `base`) and refuse any that escape it."""
    base = Path(os.path.abspath(base))
    prefixes = []
    for product in products:
        path = Path(os.path.abspath(base / product))
        if path == base or base not in path.parents:
            raise ValueError(f"product folder outside the base: {product}")
        prefixes.append(path)
    return prefixes


def digest(path):
    sha = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            sha.update(chunk)
    return sha.hexdigest()


def entry(path):
    """Describe one entry without following links."""
    if path.is_symlink():
        return {"kind": "link", "target": os.readlink(path)}
    if path.is_dir():
        return {"kind": "dir"}
    return {"kind": "file", "size": path.stat().st_size, "sha256": digest(path)}


def inside(path, prefixes):
    return any(path == prefix or prefix in path.parents for prefix in prefixes)


def fail_scan(error):
    raise error


def walk(root, skip=()):
    """Every entry under `root` (links not followed) outside `skip`, as `(path, entry)` pairs.

    A folder that cannot be listed raises instead of being skipped silently.
    """
    for folder, dirs, files in os.walk(root, followlinks=False, onerror=fail_scan):
        dirs[:] = [name for name in dirs if not inside(Path(folder) / name, skip)]
        for name in sorted(dirs + files):
            path = Path(folder) / name
            if not inside(path, skip):
                yield path, entry(path)


def snapshot(base, products):
    """Entries outside the product folders, keyed by path relative to `base`."""
    base = Path(os.path.abspath(base))
    prefixes = product_prefixes(base, products)
    return {path.relative_to(base).as_posix(): described for path, described in walk(base, prefixes)}


def leftovers(base, products):
    """Product folders (and anything inside them) still present, relative to `base`."""
    base = Path(os.path.abspath(base))
    found = []
    for prefix in product_prefixes(base, products):
        if not os.path.lexists(prefix):
            continue
        found.append(prefix.relative_to(base).as_posix())
        if prefix.is_dir() and not prefix.is_symlink():
            found.extend(path.relative_to(base).as_posix() for path, _ in walk(prefix))
    return found


def diff(before, after):
    """Human-readable differences between two snapshots."""
    problems = [f"added outside the product: {name}" for name in sorted(after.keys() - before.keys())]
    problems += [f"removed outside the product: {name}" for name in sorted(before.keys() - after.keys())]
    problems += [
        f"changed outside the product: {name}"
        for name in sorted(before.keys() & after.keys())
        if before[name] != after[name]
    ]
    return problems


def verify(base, products, before):
    problems = [f"product file left behind: {name}" for name in leftovers(base, products)]
    return problems + diff(before, snapshot(base, products))


def health_problems(state):
    """Why a launcher `state.json` does not show a healthy daemon, empty when it does."""
    if not isinstance(state, dict) or not isinstance(state.get("daemon"), dict):
        return ["launcher state has no daemon entry"]
    daemon = state["daemon"]
    problems = []
    if state.get("stopped"):
        problems.append("launcher is stopped")
    if daemon.get("pid") is None:
        problems.append("daemon is not running")
    if daemon.get("gave_up"):
        problems.append("launcher gave up on the daemon")
    if daemon.get("last_error"):
        problems.append("daemon reported an error")
    if state.get("last_error"):
        problems.append("launcher reported an error")
    return problems


def wait_healthy(
    control_dir, state_file="state.json", timeout=60.0, interval=0.5, clock=time.monotonic, sleep=time.sleep
):
    """Poll the launcher state until the daemon looks healthy; return the last problems (empty on success)."""
    path = Path(control_dir) / state_file
    deadline = clock() + timeout
    while True:
        try:
            problems = health_problems(json.loads(path.read_text(encoding="utf-8")))
        except (OSError, ValueError):
            problems = ["launcher state not readable"]
        if not problems or clock() >= deadline:
            return problems
        sleep(interval)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("snapshot", "verify"):
        command = sub.add_parser(name)
        command.add_argument("--base", required=True)
        command.add_argument("--product", action="append", required=True)
    sub.choices["snapshot"].add_argument("--out", required=True)
    sub.choices["verify"].add_argument("--snapshot", required=True)
    health = sub.add_parser("health")
    health.add_argument("--control-dir", required=True)
    health.add_argument("--timeout", type=float, default=60.0)
    args = parser.parse_args(argv)

    if args.command == "snapshot":
        Path(args.out).write_text(json.dumps(snapshot(args.base, args.product), sort_keys=True), encoding="utf-8")
        return 0
    if args.command == "verify":
        before = json.loads(Path(args.snapshot).read_text(encoding="utf-8"))
        problems = verify(args.base, args.product, before)
    else:
        problems = wait_healthy(args.control_dir, timeout=args.timeout)
    for problem in problems:
        print(f"clean-pc: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
