"""Checks for the installer-apply then uninstall-apply round trip in a temporary per-user profile.

Read-only except `seed`, which writes one synthetic file per requested user folder.

    clean_pc_e2e.py seed --local DIR --out FILE [--install-dir REL] [--folder NAME ...]
    clean_pc_e2e.py check-install --local DIR --roaming DIR [--install-dir REL] [--folder NAME ...]
    clean_pc_e2e.py check-uninstall --base DIR --report FILE --exit-code N --seeds FILE
        --snapshot FILE [--install-dir REL] [--folder NAME ...] [--shortcut NAME]
"""

import argparse
import json
import sys
from pathlib import Path

import clean_pc_check as check

JOURNAL = "installer-apply.jsonl"
SHORTCUT_DIR = "Microsoft/Windows/Start Menu/Programs"
# Creating the shortcut makes the Start Menu tree in the empty test profile and the shell makes a
# cache folder under the local data folder; uninstall removes neither yet.
SHORTCUT_SIDE_EFFECTS = ["Roaming/Microsoft", "Local/Microsoft"]
KNOWN_BLOCKED_PREFIX = "shortcut:"
SEED_NAME = "user-data.txt"
SEED_TEXT = "synthetic user data\n"


def journal_outcomes(install):
    """Last outcome per step in the journal, in first-seen order."""
    outcomes = {}
    for line in (install / JOURNAL).read_text(encoding="utf-8").splitlines():
        record = json.loads(line)
        outcomes[record["step"]] = record["outcome"]
    return outcomes


def seed(local, install_dir, folders):
    """Put one synthetic file in each user folder; returns relative path -> sha256."""
    seeds = {}
    for folder in folders:
        path = Path(local) / install_dir / folder / SEED_NAME
        path.write_text(SEED_TEXT, encoding="utf-8")
        seeds[path.relative_to(local).as_posix()] = check.digest(path)
    return seeds


def check_install(local, roaming, install_dir, folders, shortcut):
    install = Path(local) / install_dir
    problems = []
    try:
        outcomes = journal_outcomes(install)
    except (OSError, ValueError, KeyError) as error:
        return [f"journal unreadable: {error}"]
    expected = ["install_folder", *(f"folder:{name}" for name in folders)]
    if shortcut:
        expected.append(f"shortcut:start_menu:{shortcut}")
    for step in expected:
        if outcomes.get(step) not in ("done", "already_done"):
            problems.append(f"journal step not completed: {step} ({outcomes.get(step)})")
    for step, outcome in outcomes.items():
        if outcome == "failed":
            problems.append(f"journal step failed: {step}")
    for folder in folders:
        if not (install / folder).is_dir():
            problems.append(f"folder missing after install: {folder}")
    if shortcut and not (Path(roaming) / SHORTCUT_DIR / shortcut).is_file():
        problems.append(f"shortcut missing after install: {shortcut}")
    return problems


def check_uninstall(base, report, exit_code, seeds, before, install_dir, folders, shortcut):
    """Assert what uninstall-apply leaves: preserved user folders, no removed data, nothing outside."""
    base = Path(base)
    install = base / "Local" / install_dir
    problems = []
    items = {entry["id"]: entry["status"] for entry in report["items"]}
    for folder in folders:
        if items.get(f"folder:{folder}") != "preserved":
            problems.append(f"user folder not reported as preserved: {folder} ({items.get(f'folder:{folder}')})")
        if not (install / folder).is_dir():
            problems.append(f"user folder removed: {folder}")
    for name, status in items.items():
        if status == "blocked" and not name.startswith(KNOWN_BLOCKED_PREFIX) and name != "install_folder":
            problems.append(f"unexpected blocked item: {name}")
        if status == "removed" and name.startswith("folder:"):
            problems.append(f"user folder reported as removed: {name}")
    if items.get("install_folder") not in ("preserved", "blocked"):
        problems.append(f"install folder must stay while user folders exist ({items.get('install_folder')})")
    if (exit_code != 0) != ("blocked" in items.values()):
        problems.append(f"exit code {exit_code} does not match the report")
    for relative, digest in seeds.items():
        path = base / "Local" / relative
        if not path.is_file() or check.digest(path) != digest:
            problems.append(f"user file changed or removed: {relative}")
    for leftover in ("versions", "current"):
        if (install / leftover).exists():
            problems.append(f"product file left behind: {leftover}")
    for entry in sorted(path.name for path in install.iterdir()) if install.is_dir() else []:
        if entry not in (JOURNAL, *folders):
            problems.append(f"unexpected entry in the install folder: {entry}")
    products = [f"Local/{install_dir}"]
    if shortcut:
        products += SHORTCUT_SIDE_EFFECTS
    problems += check.diff(before, check.snapshot(base, products))
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("seed", "check-install", "check-uninstall"):
        command = sub.add_parser(name)
        command.add_argument("--install-dir", default="ai-develop-setup")
        command.add_argument("--folder", action="append", default=None)
    sub.choices["seed"].add_argument("--local", required=True)
    sub.choices["seed"].add_argument("--out", required=True)
    sub.choices["check-install"].add_argument("--local", required=True)
    sub.choices["check-install"].add_argument("--roaming", required=True)
    for name in ("check-install", "check-uninstall"):
        sub.choices[name].add_argument("--shortcut", default="ai-develop-setup.lnk")
    uninstall = sub.choices["check-uninstall"]
    uninstall.add_argument("--base", required=True)
    uninstall.add_argument("--report", required=True)
    uninstall.add_argument("--exit-code", type=int, required=True)
    uninstall.add_argument("--seeds", required=True)
    uninstall.add_argument("--snapshot", required=True)
    args = parser.parse_args(argv)
    folders = args.folder or ["private", "profiles"]

    if args.command == "seed":
        seeds = seed(args.local, args.install_dir, folders)
        Path(args.out).write_text(json.dumps(seeds, sort_keys=True), encoding="utf-8")
        return 0
    if args.command == "check-install":
        problems = check_install(args.local, args.roaming, args.install_dir, folders, args.shortcut)
    else:
        problems = check_uninstall(
            args.base,
            json.loads(Path(args.report).read_text(encoding="utf-8")),
            args.exit_code,
            json.loads(Path(args.seeds).read_text(encoding="utf-8")),
            json.loads(Path(args.snapshot).read_text(encoding="utf-8")),
            args.install_dir,
            folders,
            args.shortcut,
        )
    for problem in problems:
        print(f"clean-pc-e2e: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
