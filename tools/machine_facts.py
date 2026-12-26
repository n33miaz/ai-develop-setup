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
import tomllib
from pathlib import Path

CONFIG = Path(__file__).resolve().parent.parent / "defaults" / "machine-facts.toml"
UNKNOWN = "unknown"
OMITTED = "(lines omitted: size cap)"
PROBE_ARG = "/ads-probe"
POINTER = "Machine facts: read %s before writing shell commands for this machine."
PS_PROBE = "'{0} {1}' -f $PSVersionTable.PSVersion, [Console]::OutputEncoding.WebName"
REGISTRY_PATHS = (
    ("HKEY_LOCAL_MACHINE", r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
    ("HKEY_CURRENT_USER", "Environment"),
)


def load_config(path=CONFIG):
    with open(path, "rb") as handle:
        return tomllib.load(handle)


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


def split_path(value, separator=os.pathsep):
    # Relative entries are dropped: they would resolve against the current folder.
    entries = (entry.strip().strip('"') for entry in value.split(separator))
    return [entry for entry in entries if entry and os.path.isabs(entry)]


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
    if folder and not os.path.isabs(name):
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
        bash = config["sheet"]["git_bash"] or find_git_bash(agent, exts)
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
    traps = [trap for trap in config.get("traps", []) if trap["os"] in (system, "any")]
    if traps:
        lines.append("## Traps")
        lines += ["- %(text)s [%(source)s, %(date)s]" % trap for trap in traps]
    return lines


def render(lines, max_bytes):
    """Join whole lines within `max_bytes`, marking the cut when something is left out."""
    text = "".join(line + "\n" for line in lines)
    if len(text.encode("utf-8")) <= max_bytes:
        return text
    kept, size = [], len(OMITTED) + 1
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

    config = load_config(args.config)
    inject = config.get("prompt", {}).get("inject", True)
    if not isinstance(inject, bool):
        parser.error("prompt.inject must be true or false")
    # surrogateescape: bytes that are not UTF-8 come out as they went in.
    prompt = sys.stdin.buffer.read().decode("utf-8", "surrogateescape")
    if inject:
        max_bytes = args.max_bytes or config["sheet"]["max_bytes"]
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

    config = load_config(args.config)
    if args.max_bytes:
        config["sheet"]["max_bytes"] = args.max_bytes
    if args.timeout:
        config["sheet"]["timeout_seconds"] = args.timeout
    if args.git_bash:
        config["sheet"]["git_bash"] = args.git_bash
    if args.binary:
        config["binaries"]["names"] = args.binary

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
