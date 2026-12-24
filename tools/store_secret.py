"""Store the secret in the clipboard as a GitHub Actions secret, without printing it.

Checks length and prefix, sends the value to `gh secret set` through stdin and clears the
clipboard if it still holds that text. Meant for the human's own console, where a pasted value can arrive cut. Parameters
live in the `[secret]` table of `defaults/machine-facts.toml`; see `docs/machine-facts.md`.

  python tools/store_secret.py NAME [--repo OWNER/REPO] [--prefix TEXT] [--min-length N]

Exit codes: 0 stored; 1 refused, gh failed or the clipboard was not cleared; 2 stopped before
the upload by the name, the settings, a missing program or an unreadable clipboard; 3 gh did
not finish in time, so the secret may or may not have been stored.
"""

import argparse
import re
import subprocess
import sys
import threading
from pathlib import Path

import machine_facts as facts

UNKNOWN_OUTCOME = 3
SECRET_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
READ_CLIPBOARD = (
    "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; "
    "[Console]::Out.Write((Get-Clipboard -Raw))"
)
CLEAR_CLIPBOARD = "Add-Type -AssemblyName System.Windows.Forms; [Windows.Forms.Clipboard]::Clear()"


def clipboard_command(script, settings):
    return [settings["powershell"], "-NoProfile", "-NonInteractive", "-STA", "-Command",
            f"$ErrorActionPreference = 'Stop'; {script}"]


def run(argv, settings, data=None):
    """The process, with returncode None when stopped by the timeout; None when it did not start."""
    try:
        return subprocess.run(
            argv,
            input=b"" if data is None else data,
            capture_output=True,
            timeout=settings["timeout_seconds"],
            creationflags=NO_WINDOW,
        )
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(argv, None, b"", b"")
    except OSError:
        return None


def is_program(value):
    return isinstance(value, str) and value != ""


def is_flag(value):
    return isinstance(value, bool)


# The types are compared exactly because a bool is also an int.
SETTING_RULES = {
    "gh": (is_program, "a program name or absolute path"),
    "powershell": (is_program, "a program name or absolute path"),
    "timeout_seconds": (
        lambda value: type(value) in (int, float) and 0 < value <= threading.TIMEOUT_MAX,
        "a positive number of seconds",
    ),
    "min_length": (lambda value: type(value) is int and value > 0, "a positive whole number"),
    "trim": (is_flag, "true or false"),
    "clear_on_failure": (is_flag, "true or false"),
}


def check_settings(settings):
    """Why `settings` cannot be used, or None."""
    for key, (accepts, expected) in SETTING_RULES.items():
        if not accepts(settings[key]):
            return f"secret.{key} must be {expected}"
    return None


def check_value(value, settings, prefix):
    """Why `value` must not be stored, or None. The message never quotes the value."""
    if not value:
        return "the clipboard has no text"
    if len(value) < settings["min_length"]:
        return f"the clipboard has {len(value)} characters, fewer than {settings['min_length']}"
    if prefix and not value.startswith(prefix):
        return "the clipboard text does not start with the expected prefix"
    # `gh secret set` drops trailing CR and LF from stdin, so the stored value would differ.
    if value.endswith(("\r", "\n")):
        return "the clipboard text ends with a line break, which gh would drop"
    return None


def store(name, repo, prefix, settings, runner=run):
    if not SECRET_NAME.fullmatch(name):
        # The name is not quoted: it may be the secret itself, pasted in the wrong place.
        print("The secret name must have only letters, digits and underscores and not start "
              "with a digit; nothing was stored.", file=sys.stderr)
        return 2
    read = runner(clipboard_command(READ_CLIPBOARD, settings), settings)
    if read is None or read.returncode != 0:
        print("The clipboard could not be read; nothing was stored.", file=sys.stderr)
        return 2
    try:
        # A leading U+FEFF is part of the copied text: READ_CLIPBOARD writes no byte order mark.
        value = read.stdout.decode("utf-8")
    except UnicodeDecodeError:
        print("The clipboard text could not be decoded; nothing was stored.", file=sys.stderr)
        return 2
    if settings["trim"]:
        value = value.strip()

    def clear():
        """Clear the clipboard if it still holds the text read; False when it needs the human."""
        now = runner(clipboard_command(READ_CLIPBOARD, settings), settings)
        if now is None or now.returncode != 0:
            print("The clipboard could not be checked again; clear it by hand.", file=sys.stderr)
            return False
        if now.stdout != read.stdout:
            print("The clipboard changed since it was read and was left as it is.", file=sys.stderr)
            return True
        done = runner(clipboard_command(CLEAR_CLIPBOARD, settings), settings)
        if done is not None and done.returncode == 0:
            print("Clipboard cleared.")
            return True
        print("The clipboard could not be cleared; clear it by hand.", file=sys.stderr)
        return False

    def fail(reason, outcome="nothing was stored", code=1):
        print(f"{reason}; {outcome}.", file=sys.stderr)
        # Without text the clipboard may hold something else, such as an image.
        if read.stdout and settings["clear_on_failure"]:
            clear()
        elif value:
            print("The clipboard was left as it is.", file=sys.stderr)
        return code

    problem = check_value(value, settings, prefix)
    if problem:
        return fail(problem[0].upper() + problem[1:])

    target = ["--repo", repo] if repo else []
    argv = [settings["gh"], "secret", "set", *target, "--", name]
    done = runner(argv, settings, value.encode("utf-8"))
    if done is None:
        return fail("gh could not be started")
    if done.returncode is None:
        # gh may have uploaded the value before it was stopped.
        check = " ".join(["gh secret list", *target])
        return fail(f"gh did not finish in {settings['timeout_seconds']} s",
                    f"{name} may or may not have been stored; check its date with `{check}` "
                    "or run this again", UNKNOWN_OUTCOME)
    if done.returncode != 0:
        detail = done.stderr.decode("utf-8", "replace").replace(value, "***").strip()
        return fail(f"gh failed ({detail})")
    print(f"Stored {name} ({len(value)} characters).")
    return 0 if clear() else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("name", help="secret name")
    parser.add_argument("--repo", help="OWNER/REPO; default is the repository of the current folder")
    parser.add_argument("--prefix", help="text the secret must start with")
    parser.add_argument("--min-length", type=facts.positive, help="shortest accepted secret")
    parser.add_argument("--config", type=Path, default=facts.CONFIG)
    args = parser.parse_args(argv)

    chosen = facts.load_config(args.config).get("secret", {})
    if not isinstance(chosen, dict):
        print("[secret] must be a table; nothing was stored.", file=sys.stderr)
        return 2
    settings = {**facts.load_config()["secret"], **chosen}
    if args.min_length:
        settings["min_length"] = args.min_length
    # Settings and programs are checked before the clipboard is read.
    problem = check_settings(settings)
    if problem:
        print(f"{problem}; nothing was stored.", file=sys.stderr)
        return 2
    for key in ("gh", "powershell"):
        found = facts.find_program(settings[key])
        if found is None:
            print(f"{settings[key]} was not found; nothing was stored.", file=sys.stderr)
            return 2
        settings[key] = found
    return store(args.name, args.repo, args.prefix, settings)


if __name__ == "__main__":
    sys.exit(main())
