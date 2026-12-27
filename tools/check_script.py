"""Check a .ps1 meant for the human inside Windows PowerShell 5.1 with the registry PATH.

Reports parse errors, commands that do not resolve, parameters and parameter values that
5.1 lacks, non-ASCII text without a BOM, avoided commands, relative paths and a required
elevation. Prints the single command line to hand over. Parameters live in the
`[script_check]` table of `defaults/machine-facts.toml`; see `docs/machine-facts.md`.

  python tools/check_script.py FILE.ps1 [--run] [--powershell EXE] [--timeout N]
"""

import argparse
import codecs
import json
import os
import subprocess
import sys
from pathlib import Path

import machine_facts as facts

HELPER = Path(__file__).resolve().parent / "check_script.ps1"
BOMS = (codecs.BOM_UTF8, codecs.BOM_UTF16_LE, codecs.BOM_UTF16_BE)
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def non_ascii_findings(data):
    if data.startswith(BOMS):
        return []
    for number, line in enumerate(data.split(b"\n"), start=1):
        if any(byte > 0x7F for byte in line):
            return [
                {
                    "code": "non-ascii-no-bom",
                    "line": number,
                    "message": "Non-ASCII text without a BOM is read as ANSI by 5.1; save as UTF-8 with BOM.",
                }
            ]
    return []


def child_env(path_entries, settings):
    env = dict(os.environ)
    if path_entries:
        env["ADS_CHECK_PATH"] = os.pathsep.join(path_entries)
    env["ADS_CHECK_AVOID"] = ";".join(settings["avoid_commands"])
    env["ADS_CHECK_PATH_PARAMS"] = ";".join(settings["path_parameters"])
    return env


def powershell_findings(script, settings, path_entries):
    program = facts.find_program(settings["powershell"])
    if program is None:
        return None
    argv = [program, "-NoProfile", "-NonInteractive", "-File", str(HELPER), str(script)]
    try:
        done = subprocess.run(
            argv,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=settings["timeout_seconds"],
            env=child_env(path_entries, settings),
            creationflags=NO_WINDOW,
        )
        text = done.stdout.decode("utf-8-sig", "replace").strip()
        found = json.loads(text) if done.returncode == 0 and text else None
    except (OSError, subprocess.SubprocessError, ValueError):
        found = None
    if found is None:
        return None
    return [found] if isinstance(found, dict) else found


def hand_over_line(script, settings):
    return f'{settings["powershell"]} -NoProfile -ExecutionPolicy Bypass -File "{script}"'


def check(script, settings, path_entries):
    """Findings for `script`, or None when Windows PowerShell 5.1 could not be run."""
    findings = non_ascii_findings(script.read_bytes())
    live = powershell_findings(script, settings, path_entries)
    if live is None:
        return None
    return findings + live


def run_like_human(script, settings, path_entries):
    program = facts.find_program(settings["powershell"])
    if program is None:
        return None, f'{settings["powershell"]} was not found'
    env = dict(os.environ)
    if path_entries:
        env["PATH"] = os.pathsep.join(path_entries)
    argv = [program, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", str(script)]
    try:
        done = subprocess.run(
            argv,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=settings["timeout_seconds"],
            env=env,
            cwd=script.parent,
            creationflags=NO_WINDOW,
        )
    except (OSError, subprocess.SubprocessError) as error:
        return None, str(error)
    return done.returncode, done.stdout.decode("utf-8", "replace") + done.stderr.decode("utf-8", "replace")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("script", type=Path)
    parser.add_argument("--config", type=Path, default=facts.CONFIG)
    parser.add_argument("--powershell", help="Windows PowerShell 5.1 executable")
    parser.add_argument("--timeout", type=facts.positive, help="seconds per run")
    parser.add_argument("--run", action="store_true", help="run a clean script the way the human would (read-only scripts only)")
    args = parser.parse_args(argv)

    try:
        settings = facts.load_table(
            args.config, "script_check", powershell=args.powershell, timeout_seconds=args.timeout
        )
    except ValueError as error:
        print(f"{error}; nothing was checked.", file=sys.stderr)
        return 2
    script = args.script.resolve()
    if not script.is_file():
        print(f"missing script: {script}", file=sys.stderr)
        return 2

    path_entries = facts.human_path()
    findings = check(script, settings, path_entries)
    if findings is None:
        print("Windows PowerShell 5.1 could not be run; nothing was checked.", file=sys.stderr)
        return 2
    for item in findings:
        print(f'{script.name}:{item["line"]}: {item["code"]}: {item["message"]}')
    if findings:
        return 1
    print("clean")
    print(hand_over_line(script, settings))
    if args.run:
        code, output = run_like_human(script, settings, path_entries)
        sys.stdout.write(output or "")
        return 3 if code is None else min(code, 1)
    return 0


if __name__ == "__main__":
    sys.exit(main())
