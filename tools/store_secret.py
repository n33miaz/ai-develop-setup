"""Store the secret in the clipboard as a GitHub Actions secret, without printing it.

Checks length and prefix, sends the value to `gh secret set` through stdin and clears the
clipboard. Meant for the human's own console, where a pasted value can arrive cut. Parameters
live in the `[secret]` table of `defaults/machine-facts.toml`; see `docs/machine-facts.md`.

  python tools/store_secret.py NAME [--repo OWNER/REPO] [--prefix TEXT] [--min-length N]
"""

import argparse
import subprocess
import sys
from pathlib import Path

import machine_facts as facts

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
    read = runner(clipboard_command(READ_CLIPBOARD, settings), settings)
    if read is None or read.returncode != 0:
        print("The clipboard could not be read; nothing was stored.", file=sys.stderr)
        return 2
    value = read.stdout.decode("utf-8-sig", "replace")
    if settings["trim"]:
        value = value.strip()

    def clear():
        done = runner(clipboard_command(CLEAR_CLIPBOARD, settings), settings)
        if done is not None and done.returncode == 0:
            print("Clipboard cleared.")
            return True
        print("The clipboard could not be cleared; clear it by hand.", file=sys.stderr)
        return False

    def fail(reason, outcome="nothing was stored"):
        print(f"{reason}; {outcome}.", file=sys.stderr)
        if settings["clear_on_failure"]:
            clear()
        elif value:
            print("The clipboard was left as it is.", file=sys.stderr)
        return 1

    problem = check_value(value, settings, prefix)
    if problem:
        return fail(problem[0].upper() + problem[1:])

    target = ["--repo", repo] if repo else []
    done = runner([settings["gh"], "secret", "set", name, *target], settings, value.encode("utf-8"))
    if done is None:
        return fail("gh could not be started")
    if done.returncode is None:
        # gh may have uploaded the value before it was stopped.
        check = " ".join(["gh secret list", *target])
        return fail(f"gh did not finish in {settings['timeout_seconds']} s",
                    f"{name} may or may not have been stored; check its date with `{check}` "
                    "or run this again")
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

    settings = {**facts.load_config()["secret"], **facts.load_config(args.config).get("secret", {})}
    if args.min_length:
        settings["min_length"] = args.min_length
    # Both are checked before the clipboard is read.
    for key in ("gh", "powershell"):
        found = facts.find_program(settings[key])
        if found is None:
            print(f"{settings[key]} was not found; nothing was stored.", file=sys.stderr)
            return 2
        settings[key] = found
    return store(args.name, args.repo, args.prefix, settings)


if __name__ == "__main__":
    sys.exit(main())
