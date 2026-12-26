#!/usr/bin/env python3
"""Drop recorder hook events that belong to a guarded work folder.

Usage:
    memory_capture_guard.py [--] [HOOK_COMMAND [ARGS...]]
    memory_capture_guard.py --check SETTINGS.json [SETTINGS.json ...]

Parameters (environment):
    ADS_CAPTURE_GUARD_FOLDERS    guarded folders, separated by ";" (default empty: guard inactive)
    ADS_CAPTURE_GUARD_HOOK       real hook command, used when no command is given as arguments
    ADS_CAPTURE_GUARD_DIR_VARS   names of variables holding the project directory,
                                 separated by ";" (default CLAUDE_PROJECT_DIR)
"""
import json
import os
import re
import shlex
import shutil
import subprocess
import sys

ENV_FOLDERS = "ADS_CAPTURE_GUARD_FOLDERS"
ENV_HOOK = "ADS_CAPTURE_GUARD_HOOK"
ENV_DIR_VARS = "ADS_CAPTURE_GUARD_DIR_VARS"
DEFAULT_DIR_VARS = "CLAUDE_PROJECT_DIR"
SELF_NAME = "memory_capture_guard"

# Also takes the components "." between two separators.
_SEPARATORS = re.compile(r"[\\/]+(?:\.[\\/]+)*")
_DRIVE = re.compile(r"^[a-z]:")
_DEVICES = ("//./", "//?/", "/??/")


def components(folder, as_written=False):
    """The parts of a guarded folder as the policy reads them, or ValueError for one it refuses.

    Windows ignores the final dots and spaces of a name; `as_written` keeps them.
    """
    text = folder.strip().lower().replace("\\", "/")
    if text.startswith("//?/") and _DRIVE.match(text[4:]):
        text = text[4:]
    if text.startswith(_DEVICES):
        raise ValueError("a guarded folder must not be a device path")
    parts = []
    for part in _DRIVE.sub(lambda drive: drive.group() + "/", text).split("/"):
        if part == "..":
            if not parts or _DRIVE.match(parts[-1]):
                raise ValueError("a guarded folder leaves its root")
            parts.pop()
        elif part not in ("", "."):
            parts.append(part if as_written else part.rstrip(". ") or part)
    return parts


def split_list(value):
    return [item.strip() for item in (value or "").split(";") if item.strip()]


def _drive(parts):
    """The letter of the drive and the parts below it; no letter when the folder is in no drive."""
    if parts and _DRIVE.match(parts[0]):
        return parts[0][0], parts[1:]
    for mount in (["mnt", "host"], ["mnt"], ["cygdrive"], []):
        at = len(mount)
        if parts[:at] == mount and re.fullmatch("[a-z]", "".join(parts[at:at + 1])):
            return parts[at], parts[at + 1:]
    return None, parts


def shapes(folder, as_written=False):
    """The spellings of a guarded folder, the same as in `crates/core/src/memory_layers.rs`."""
    parts = components(folder, as_written)
    if not parts:
        return []
    letter, rest = _drive(parts)
    tail = "".join(f"/{part}" for part in rest)
    if letter is None:
        return [tail if folder.strip()[0] in "\\/" else tail[1:]]
    return [f"{start}{tail}" for start in (
        f"{letter}:", f"/{letter}", f"/mnt/{letter}", f"/cygdrive/{letter}", f"/mnt/host/{letter}", f"{letter}$",
    )]


def _before(shape):
    # A mount folder may be inside another root, such as the one of a distribution.
    return "" if shape.startswith(("/mnt/", "/cygdrive/")) else "(?<![a-z0-9])"


def _compile(folder):
    found = shapes(folder)
    if not found:
        raise ValueError("empty guarded folder")
    patterns = []
    for shape in found:
        # Each folder of the path may end in dots and spaces.
        path = re.sub(r"(?<=[^/])/", lambda _: "[. ]*/", re.escape(shape))
        # Dots alone end a sentence, not a longer name.
        patterns.append(rf"{_before(shape)}{path}(?!\.*[a-z0-9_-])")
    # A tool may keep the final dots and spaces of a name in the dashed form, each as one more "-".
    for shape in dict.fromkeys(found + shapes(folder, as_written=True)):
        dashed = re.sub(r"[^a-z0-9]", "-", shape)
        # The dashed form cannot tell a sub-folder from a longer name: "-" after it counts as a match.
        patterns.append(rf"{_before(shape)}{re.escape(dashed)}(?!\.*[a-z0-9_])")
    return re.compile("|".join(patterns))


def build_matchers(folders):
    return [_compile(folder) for folder in folders]


def event_text(raw):
    """Raw text plus every decoded JSON string, so escaped forms are seen both ways."""
    text = raw.decode("utf-8", errors="replace")
    parts = [text]
    try:
        stack = [json.loads(text)]
    except ValueError:
        stack = []
    while stack:
        item = stack.pop()
        if isinstance(item, str):
            parts.append(item)
        elif isinstance(item, dict):
            stack.extend(item.keys())
            stack.extend(item.values())
        elif isinstance(item, list):
            stack.extend(item)
    return "\n".join(parts)


def mentions(matchers, text):
    normalized = _SEPARATORS.sub("/", text.lower())
    return any(matcher.search(normalized) for matcher in matchers)


def inside(matchers, path):
    return bool(path) and mentions(matchers, path)


def should_drop(raw, env, cwd):
    folders = split_list(env.get(ENV_FOLDERS))
    if not folders:
        return False
    matchers = build_matchers(folders)
    dirs = [cwd] + [env.get(name, "") for name in split_list(env.get(ENV_DIR_VARS) or DEFAULT_DIR_VARS)]
    if any(inside(matchers, d) for d in dirs):
        return True
    return mentions(matchers, event_text(raw))


def split_command(text):
    if os.name == "nt":
        return [part.strip('"') for part in shlex.split(text, posix=False)]
    return shlex.split(text)


def hook_command(argv, env):
    if argv:
        return list(argv)
    return split_command(env.get(ENV_HOOK, "")) if env.get(ENV_HOOK, "").strip() else []


def forward(command, raw):
    exe = shutil.which(command[0])
    if exe is None:
        return 0
    try:
        done = subprocess.run([exe, *command[1:]], input=raw, stdout=subprocess.PIPE, check=False)
    except OSError:
        return 0
    sys.stdout.buffer.write(done.stdout)
    sys.stdout.buffer.flush()
    return done.returncode


def run_guard(argv, env=None, cwd=None, stdin=None):
    env = os.environ if env is None else env
    try:
        raw = (sys.stdin.buffer if stdin is None else stdin).read()
        if should_drop(raw, env, os.getcwd() if cwd is None else cwd):
            return 0
        command = hook_command(argv, env)
    except Exception:
        return 0
    if not command:
        return 0
    try:
        return forward(command, raw)
    except Exception:
        return 0


def _commands(node):
    """Yield (event, command) for every hook command in a settings document."""
    hooks = node.get("hooks") if isinstance(node, dict) else None
    if not isinstance(hooks, dict):
        return
    for event, groups in hooks.items():
        stack = [groups]
        while stack:
            item = stack.pop()
            if isinstance(item, dict):
                if isinstance(item.get("command"), str):
                    yield event, item["command"]
                stack.extend(item.values())
            elif isinstance(item, list):
                stack.extend(item)


def _squash(text):
    return " ".join(text.replace('"', "").replace("'", "").split()).lower()


def check(files, env=None, out=None):
    """Report hook entries that call the recorder without the guard. Exit 1 if any, 2 on error."""
    env = os.environ if env is None else env
    out = sys.stdout if out is None else out
    recorder = _squash(env.get(ENV_HOOK, ""))
    if not recorder or not files:
        print(f"usage: --check SETTINGS.json ...  (and set {ENV_HOOK} to the recorder command)", file=sys.stderr)
        return 2
    status = 0
    for name in files:
        try:
            with open(name, encoding="utf-8") as handle:
                document = json.load(handle)
        except (OSError, ValueError) as error:
            print(f"{name}: unreadable ({type(error).__name__})", file=sys.stderr)
            status = 2
            continue
        for event, command in _commands(document):
            squashed = _squash(command)
            if recorder in squashed and SELF_NAME not in squashed:
                print(f"{name}: {event}: calls the recorder directly: {command}", file=out)
                status = max(status, 1)
    return status


def main(argv):
    if argv and argv[0] == "--check":
        return check(argv[1:])
    if argv and argv[0] == "--":
        argv = argv[1:]
    return run_guard(argv)


if __name__ == "__main__":
    try:
        code = main(sys.argv[1:])
    except Exception:
        code = 0
    sys.exit(code)
