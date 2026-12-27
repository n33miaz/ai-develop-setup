"""Store the secret in the clipboard as a GitHub Actions secret, without printing it.

Checks length and prefix, sends the value to `gh secret set` through stdin and clears the
clipboard if it still holds that copy. Meant for the human's own console, where a pasted value
can arrive cut. Parameters live in the `[secret]` table of `defaults/machine-facts.toml`; see
`docs/machine-facts.md`.

  python tools/store_secret.py NAME [--repo OWNER/REPO] [--prefix TEXT] [--min-length N]

Exit codes: 0 stored; 1 refused, gh failed or the clipboard was not cleared; 2 stopped before
the upload by the name, the settings, the repository, a missing program or an unreadable
clipboard; 3 gh did not finish in time, so the secret may or may not have been stored.
"""

import argparse
import os
import re
import subprocess
import sys
from pathlib import Path

import machine_facts as facts

UNKNOWN_OUTCOME = 3
SECRET_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
# Windows gives a new number to every copy, whatever its formats.
CLIPBOARD_TYPE = "$clip = Add-Type -PassThru -Namespace Ads -Name Clip -MemberDefinition '%s'; " % " ".join(
    f'[DllImport("user32.dll")] public static extern {function};' for function in (
        "uint GetClipboardSequenceNumber()", "bool OpenClipboard(IntPtr owner)",
        "bool EmptyClipboard()", "bool CloseClipboard()"))
# Writes the number of the copy, a line feed and the text. The first read makes the program that
# copied deliver a text it only promised, which raises the number; a copy made after the number is
# taken counts as another one. The number 0 means no access to the clipboard.
# The strict encoder runs over the whole text at once: a console writer would hold back an
# unpaired surrogate at the end instead of failing.
READ_CLIPBOARD = CLIPBOARD_TYPE + (
    "$null = Get-Clipboard -Raw; "
    "$copy = $clip::GetClipboardSequenceNumber(); if ($copy -eq 0) { exit 1 }; "
    "$bytes = (New-Object Text.UTF8Encoding $false, $true).GetBytes("
    "[string]$copy + [char]10 + [string](Get-Clipboard -Raw)); "
    "[Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)"
)
CHANGED = 10
# The number of the copy that was read comes through stdin. While the script holds the clipboard no
# other program can change it, so the copy that is compared is the one that is cleared.
CLEAR_IF_SAME = CLIPBOARD_TYPE + (
    "$before = [uint32](@($input) -join ''); $tries = 1; "
    "while (-not $clip::OpenClipboard([IntPtr]::Zero)) "
    "{ if ($tries++ -ge 10) { exit 1 }; Start-Sleep -Milliseconds 100 }; "
    "try { $now = $clip::GetClipboardSequenceNumber(); if ($now -eq 0) { exit 1 }; "
    f"if ($now -ne $before) {{ exit {CHANGED} }}; "
    "if (-not $clip::EmptyClipboard()) { exit 1 } } finally { $null = $clip::CloseClipboard() }"
)


def clipboard_command(script, settings):
    return [settings["powershell"], "-NoProfile", "-NonInteractive", "-STA", "-Command",
            f"$ErrorActionPreference = 'Stop'; {script}"]


def child_env(git_dir=None):
    """The environment without relative PATH entries and without lookups in the current folder."""
    env = dict(os.environ)
    env["PATH"] = os.pathsep.join(facts.split_path(env.get("PATH", "")))
    # In capitals because that is how `os.environ` keeps the names on Windows.
    env["NODEFAULTCURRENTDIRECTORYINEXEPATH"] = "1"
    if git_dir:
        env["GIT_DIR"] = git_dir
    return env


def run(argv, settings, data=None, git_dir=None):
    """The process, with returncode None when stopped by the timeout; None when it did not start.

    It runs in the folder of its own program, never in the current one.
    """
    try:
        return subprocess.run(
            argv,
            input=b"" if data is None else data,
            capture_output=True,
            timeout=settings["timeout_seconds"],
            cwd=os.path.dirname(argv[0]),
            env=child_env(git_dir),
            creationflags=NO_WINDOW,
        )
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(argv, None, b"", b"")
    except OSError:
        return None


def find_git_dir(settings, runner=run):
    """Git folder of the current folder, or None. Git also checks here who owns it."""
    git = facts.find_program("git")
    if git is None:
        return None
    done = runner([git, "-C", os.getcwd(), "rev-parse", "--absolute-git-dir"], settings)
    if done is None or done.returncode != 0:
        return None
    return os.fsdecode(done.stdout).rstrip("\r\n") or None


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


def store(name, repo, prefix, settings, runner=run, git_dir=None):
    if not SECRET_NAME.fullmatch(name):
        # The name is not quoted: it may be the secret itself, pasted in the wrong place.
        print("The secret name must have only letters, digits and underscores and not start "
              "with a digit; nothing was stored.", file=sys.stderr)
        return 2
    # GitHub ignores the case of the names, so it is ignored here too.
    if prefix and name.casefold().startswith(prefix.casefold()):
        print("The secret name starts with the expected prefix of the secret; nothing was stored.",
              file=sys.stderr)
        return 2
    read = runner(clipboard_command(READ_CLIPBOARD, settings), settings)
    copy, line_end, data = read.stdout.partition(b"\n") if read else (b"", b"", b"")
    if not line_end or not copy.isdigit() or read.returncode != 0:
        print("The clipboard could not be read; nothing was stored.", file=sys.stderr)
        return 2
    try:
        # A leading U+FEFF is part of the copied text: READ_CLIPBOARD writes no byte order mark.
        value = data.decode("utf-8")
    except UnicodeDecodeError:
        print("The clipboard text could not be decoded; nothing was stored.", file=sys.stderr)
        return 2
    if name.casefold() == value.strip().casefold():
        print("The secret name is the clipboard text; nothing was stored and the clipboard was "
              "left as it is.", file=sys.stderr)
        return 2
    if settings["trim"]:
        value = value.strip()

    def clear():
        """Clear the clipboard if it still holds the copy read; False when it needs the human."""
        done = runner(clipboard_command(CLEAR_IF_SAME, settings), settings, copy)
        if done is not None and done.returncode == CHANGED:
            print("The clipboard changed since it was read and was left as it is.", file=sys.stderr)
            return True
        if done is not None and done.returncode == 0:
            print("Clipboard cleared.")
            return True
        print("The clipboard could not be cleared; clear it by hand.", file=sys.stderr)
        return False

    def fail(reason, outcome="nothing was stored", code=1):
        print(f"{reason}; {outcome}.", file=sys.stderr)
        # Without text the clipboard may hold something else, such as an image.
        if data and settings["clear_on_failure"]:
            clear()
        elif value:
            print("The clipboard was left as it is.", file=sys.stderr)
        return code

    problem = check_value(value, settings, prefix)
    if problem:
        return fail(problem[0].upper() + problem[1:])

    target = ["--repo", repo] if repo else []
    argv = [settings["gh"], "secret", "set", *target, "--", name]
    done = runner(argv, settings, value.encode("utf-8"), git_dir)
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
        return fail(f"gh failed ({detail or f'exit code {done.returncode}'})")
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

    # Settings, programs and repository are checked before the clipboard is read.
    try:
        settings = facts.load_table(args.config, "secret", min_length=args.min_length)
    except ValueError as error:
        print(f"{error}; nothing was stored.", file=sys.stderr)
        return 2
    for key in ("gh", "powershell"):
        found = facts.find_program(settings[key])
        if found is None:
            print(f"{settings[key]} was not found; nothing was stored.", file=sys.stderr)
            return 2
        settings[key] = found
    git_dir = None
    if not args.repo and not os.environ.get("GH_REPO"):
        git_dir = find_git_dir(settings)
        if git_dir is None:
            print("The repository of the current folder was not found; use --repo. "
                  "Nothing was stored.", file=sys.stderr)
            return 2
    return store(args.name, args.repo, args.prefix, settings, git_dir=git_dir)


if __name__ == "__main__":
    sys.exit(main())
