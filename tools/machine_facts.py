"""Short machine fact sheet from live checks, for whoever writes shell commands here.

Run it from the shell the agent uses: that process PATH is compared with the PATH a new
console of the human gets from the Windows registry. The sheet never carries a path or a
user name. Parameters live in `defaults/machine-facts.toml`; see `docs/machine-facts.md`.

  python tools/machine_facts.py [--out FILE] [--max-bytes N] [--binary NAME]...
  python tools/machine_facts.py compose --kind executor|coordination --sheet FILE < PROMPT
"""

import argparse
import datetime
import os
import platform
import subprocess
import sys
import threading
import tomllib
from pathlib import Path, PurePath

CONFIG = Path(__file__).resolve().parent.parent / "defaults" / "machine-facts.toml"
UNKNOWN = "unknown"
OMITTED = "(lines omitted: size cap)"
SMALLEST_CAP = len(OMITTED) + 1
PROBE_ARG = "/ads-probe"
POINTER = "Machine facts: read %s before writing shell commands for this machine."
PS_PROBE = "'{0} {1}' -f $PSVersionTable.PSVersion, [Console]::OutputEncoding.WebName"
REGISTRY_PATHS = (
    ("HKEY_LOCAL_MACHINE", r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
    ("HKEY_CURRENT_USER", "Environment"),
)


def load_config(path=CONFIG):
    """The settings of `path`; ValueError with its name when it cannot be read or parsed."""
    try:
        with open(path, "rb") as handle:
            return tomllib.load(handle)
    except (OSError, ValueError) as error:
        raise ValueError(f"{path} could not be read: {getattr(error, 'strerror', None) or error}") from error


def is_flag(value):
    return isinstance(value, bool)


def is_text(value):
    return isinstance(value, str)


def is_filled(value):
    return isinstance(value, str) and value != ""


def is_name_list(value):
    return isinstance(value, list) and all(is_filled(item) for item in value)


# The numbers compare the exact type because a bool is also an int.
FLAG = (is_flag, "true or false")
PROGRAM = (is_filled, "a program name or absolute path")
NAMES = (is_name_list, "a list of names")
COUNT = (lambda value: type(value) is int and value > 0, "a positive whole number")
SECONDS = (
    lambda value: type(value) in (int, float) and 0 < value <= threading.TIMEOUT_MAX,
    "a positive number of seconds",
)
SETTING_RULES = {
    "sheet": {
        "max_bytes": (
            lambda value: type(value) is int and value >= SMALLEST_CAP,
            f"a whole number of at least {SMALLEST_CAP}, the size of the mark of a cut sheet",
        ),
        "timeout_seconds": SECONDS,
        "git_bash": (is_text, "a program name, an absolute path or empty"),
    },
    "prompt": {"inject": FLAG},
    "binaries": {"names": NAMES},
    "script_check": {
        "powershell": PROGRAM,
        "timeout_seconds": SECONDS,
        "avoid_commands": NAMES,
        "path_parameters": NAMES,
    },
    "secret": {
        "gh": PROGRAM,
        "powershell": PROGRAM,
        "timeout_seconds": SECONDS,
        "min_length": COUNT,
        "trim": FLAG,
        "clear_on_failure": FLAG,
    },
}
FILLED = (is_filled, "a text that is not empty")
TRAP_RULES = {
    "os": (lambda value: value in ("windows", "posix", "any"), "windows, posix or any"),
    "text": FILLED,
    "source": FILLED,
    "date": FILLED,
}


def load_table(path, name, **given):
    """Table `name` of `path` over the defaults, with the options that are not None on top.

    Raises ValueError with a message for the user when a value cannot be used.
    """
    chosen = load_config(path).get(name, {})
    if not isinstance(chosen, dict):
        raise ValueError(f"[{name}] must be a table")
    options = {key: value for key, value in given.items() if value is not None}
    table = {**load_config()[name], **chosen, **options}
    for key, (accepts, expected) in SETTING_RULES[name].items():
        if not accepts(table[key]):
            raise ValueError(f"{name}.{key} must be {expected}")
    return table


def load_traps(path):
    traps = load_config(path).get("traps", [])
    if not isinstance(traps, list) or not all(isinstance(trap, dict) for trap in traps):
        raise ValueError(f"{path}: traps must be a list of tables with " + ", ".join(TRAP_RULES))
    for trap in traps:
        for key, (accepts, expected) in TRAP_RULES.items():
            if not accepts(trap.get(key)):
                raise ValueError(f"{path}: traps.{key} must be {expected}")
    return traps


def run(argv, timeout):
    """First output line of `argv`, or None when it cannot be run or fails."""
    try:
        done = subprocess.run(
            argv,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            timeout=timeout,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
    except (OSError, subprocess.SubprocessError):
        return None
    lines = done.stdout.decode("utf-8", "replace").strip().splitlines()
    return lines[0].strip() if done.returncode == 0 and lines else None


def is_absolute(path):
    # Not `os.path.isabs`: before Python 3.13 it accepts `\tools`, at the root of the current drive.
    return PurePath(path).is_absolute()


def split_path(value, separator=os.pathsep):
    # Relative entries are dropped: they would resolve against the current folder.
    entries = (entry.strip().strip('"') for entry in value.split(separator))
    return [entry for entry in entries if is_absolute(entry)]


def human_path():
    """PATH entries a new console gets from the registry; None outside Windows."""
    try:
        import winreg
    except ImportError:
        return None
    values = []
    for hive, key in REGISTRY_PATHS:
        try:
            with winreg.OpenKey(getattr(winreg, hive), key) as handle:
                values.append(os.path.expandvars(winreg.QueryValueEx(handle, "Path")[0]))
        except FileNotFoundError:
            continue
        except OSError:
            return None
    return split_path(";".join(values)) or None


def extensions(windows):
    if not windows:
        return [""]
    return os.environ.get("PATHEXT", ".COM;.EXE;.BAT;.CMD").lower().split(";")


def resolve(name, entries, exts):
    for entry in entries:
        for ext in exts:
            candidate = os.path.join(entry, name + ext)
            if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
                return candidate
    return None


def find_program(name):
    """Absolute path of a program given by name or absolute path, or None.

    Run this path, not the name: Windows looks a bare name up in the current folder first.
    """
    folder, base = os.path.split(name)
    if not base or (folder and not is_absolute(name)):
        return None
    known = [ext for ext in extensions(os.name == "nt") if ext]
    exts = [""] if not known or os.path.splitext(base)[1].lower() in known else known
    return resolve(base, [folder] if folder else split_path(os.environ.get("PATH", "")), exts)


def same_file(first, second):
    return os.path.normcase(os.path.realpath(first)) == os.path.normcase(os.path.realpath(second))


def binary_lines(names, agent, human, exts):
    groups = {}
    for name in names:
        mine = resolve(name, agent, exts)
        if human is None:
            label = "found" if mine else "not found"
        else:
            theirs = resolve(name, human, exts)
            if mine and theirs:
                label = "both" if same_file(mine, theirs) else "both, but a different file"
            elif mine:
                label = "agent only"
            elif theirs:
                label = "human only"
            else:
                label = "not found"
        groups.setdefault(label, []).append(name)
    order = ("agent only", "both, but a different file", "human only", "not found", "both", "found")
    return ["- %s: %s" % (label, ", ".join(groups[label])) for label in order if label in groups]


def find_git_bash(agent, exts):
    # Looked up next to git, because `bash` on the Windows PATH may be the WSL launcher.
    git = resolve("git", agent, exts)
    if not git:
        return None
    for root in list(Path(git).resolve().parents)[1:3]:
        candidate = root / "bin" / "bash.exe"
        if candidate.is_file():
            return str(candidate)
    return None


def shell_lines(agent, exts, timeout, probe):
    lines = []
    for label, name in (("Windows PowerShell", "powershell"), ("pwsh", "pwsh")):
        found = resolve(name, agent, exts)
        if not found:
            lines.append("- %s: not found" % label)
            continue
        answer = probe([found, "-NoProfile", "-NonInteractive", "-Command", PS_PROBE], timeout)
        version, _, encoding = (answer or "").partition(" ")
        lines.append(
            "- %s: %s, writes %s to a pipe" % (label, version or UNKNOWN, encoding or UNKNOWN)
        )
    return lines


def git_bash_lines(bash, timeout, probe):
    if not bash:
        return ["- Git Bash: not found"]
    version = probe([bash, "-c", 'echo "$BASH_VERSION"'], timeout)
    script = 'exec "$0" -I -c "import sys; print(sys.argv[1])" ' + PROBE_ARG
    received = probe([bash, "-c", script, sys.executable], timeout)
    if received is None:
        converts = UNKNOWN
    elif received == PROBE_ARG:
        converts = "kept as typed"
    else:
        converts = "rewritten to a Windows path (MSYS_NO_PATHCONV=1 stops it)"
    return [
        "- Git Bash: %s" % (version or UNKNOWN),
        "- Git Bash `/x` arguments to Windows programs: %s" % converts,
    ]


def build_lines(config, *, windows, agent, human, today, probe=run):
    timeout = config["sheet"]["timeout_seconds"]
    exts = extensions(windows)
    lines = [
        "# Machine facts (%s)" % today,
        "OS: %s %s" % (platform.system(), platform.release()),
        "## Shells",
    ]
    if windows:
        lines += shell_lines(agent, exts, timeout, probe)
        chosen = config["sheet"]["git_bash"]
        bash = find_program(chosen) if chosen else find_git_bash(agent, exts)
        lines += git_bash_lines(bash, timeout, probe)
    else:
        bash = resolve("bash", agent, exts)
        version = probe([bash, "-c", 'echo "$BASH_VERSION"'], timeout) if bash else None
        lines.append("- bash: %s" % (version or UNKNOWN))
    encoding = probe([sys.executable, "-c", "import sys; print(sys.stdout.encoding)"], timeout)
    lines.append("- Python %s, piped stdout: %s" % (platform.python_version(), encoding or UNKNOWN))

    lines.append("## Binaries")
    lines += binary_lines(config["binaries"]["names"], agent, human, exts)
    if human is None:
        lines.append("- human console PATH: %s" % UNKNOWN)
    else:
        known = {os.path.normcase(os.path.normpath(entry)) for entry in human}
        extra = {os.path.normcase(os.path.normpath(entry)) for entry in agent} - known
        lines.append("- PATH entries only the agent has: %d" % len(extra))

    system = "windows" if windows else "posix"
    traps = [trap for trap in config["traps"] if trap["os"] in (system, "any")]
    if traps:
        lines.append("## Traps")
        lines += ["- %(text)s [%(source)s, %(date)s]" % trap for trap in traps]
    return lines


def render(lines, max_bytes):
    """Join whole lines within `max_bytes`, marking the cut when something is left out."""
    text = "".join(line + "\n" for line in lines)
    if len(text.encode("utf-8")) <= max_bytes:
        return text
    kept, size = [], SMALLEST_CAP
    for line in lines:
        size += len(line.encode("utf-8")) + 1
        if size > max_bytes:
            break
        kept.append(line)
    return "".join(line + "\n" for line in kept + [OMITTED])


def compose(prompt, kind, sheet, max_bytes):
    """`prompt` plus the sheet block (executor) or a pointer to it (coordination)."""
    try:
        lines = Path(sheet).read_text(encoding="utf-8-sig", errors="replace").splitlines()
    except FileNotFoundError:
        return prompt
    if not lines:
        return prompt
    block = render(lines, max_bytes) if kind == "executor" else POINTER % sheet + "\n"
    head = prompt.rstrip("\r\n")
    return head + "\n\n" + block if head else block


def positive(value):
    number = int(value)
    if number <= 0:
        raise argparse.ArgumentTypeError("must be greater than zero")
    return number


def compose_main(argv):
    parser = argparse.ArgumentParser(
        prog="machine_facts.py compose",
        description="Read a prompt from stdin and write it with the sheet to stdout.",
    )
    parser.add_argument("--kind", choices=("executor", "coordination"), required=True)
    parser.add_argument("--sheet", required=True, help="sheet file; missing changes nothing")
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--max-bytes", type=positive)
    args = parser.parse_args(argv)

    try:
        inject = load_table(args.config, "prompt")["inject"]
        max_bytes = load_table(args.config, "sheet", max_bytes=args.max_bytes)["max_bytes"]
    except ValueError as error:
        parser.error(str(error))
    # surrogateescape: bytes that are not UTF-8 come out as they went in.
    prompt = sys.stdin.buffer.read().decode("utf-8", "surrogateescape")
    if inject:
        prompt = compose(prompt, args.kind, args.sheet, max_bytes)
    sys.stdout.buffer.write(prompt.encode("utf-8", "surrogateescape"))
    return 0


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["compose"]:
        return compose_main(argv[1:])
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--out", type=Path, help="write the sheet here instead of stdout")
    parser.add_argument("--max-bytes", type=positive)
    parser.add_argument("--timeout", type=positive, help="seconds per live check")
    parser.add_argument("--git-bash", help="bash.exe to check instead of the one next to git")
    parser.add_argument("--binary", action="append", help="replaces the configured list")
    args = parser.parse_args(argv)

    try:
        config = {
            "sheet": load_table(
                args.config,
                "sheet",
                max_bytes=args.max_bytes,
                timeout_seconds=args.timeout,
                git_bash=args.git_bash,
            ),
            "binaries": load_table(args.config, "binaries", names=args.binary),
            "traps": load_traps(args.config),
        }
    except ValueError as error:
        parser.error(str(error))

    lines = build_lines(
        config,
        windows=os.name == "nt",
        agent=split_path(os.environ.get("PATH", "")),
        human=human_path(),
        today=datetime.date.today().isoformat(),
    )
    sheet = render(lines, config["sheet"]["max_bytes"])
    if args.out:
        args.out.write_text(sheet, encoding="utf-8", newline="\n")
    else:
        sys.stdout.buffer.write(sheet.encode("utf-8"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
