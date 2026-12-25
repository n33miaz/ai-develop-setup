"""Helpers shared by the tests that read or run the GitHub workflow files."""

import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"

_WRITE_GRANT = re.compile(r"""(?<![\w-])["']?([\w-]+)["']?[ \t]*:[ \t]*["']?write(?![\w-])""")
_WRITE_ALL = re.compile(r"(?<![\w-])write-all(?![\w-])")


def workflow_files():
    return sorted(WORKFLOWS.glob("*.y*ml"))


def workflow_jobs(path):
    """Header and body of each job in the workflow, split by the two-column indent under `jobs:`."""
    header, body = path.read_text(encoding="utf-8").split("\njobs:\n", 1)
    jobs, name = {}, None
    for line in body.splitlines():
        if line.startswith("  ") and not line.startswith("   ") and line.rstrip().endswith(":"):
            name = line.strip()[:-1]
            jobs[name] = []
        elif name:
            jobs[name].append(line)
    return header, {key: "\n".join(lines) for key, lines in jobs.items()}


def run_bodies(text):
    """Body of each `run: |` block in the text."""
    lines = text.splitlines()
    for at, line in enumerate(lines):
        key = re.match(r"^( *)(?:- )?run: \|", line)
        if not key:
            continue
        indent = len(key[1])
        body = []
        for inner in lines[at + 1 :]:
            if inner.strip() and len(inner) - len(inner.lstrip(" ")) <= indent:
                break
            body.append(inner)
        yield "\n".join(body)


def _strip_yaml_comments(text):
    code_lines = []
    for line in text.splitlines():
        quote = None
        escaped = False
        index = 0
        while index < len(line):
            char = line[index]
            if quote == '"':
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '"':
                    quote = None
            elif quote == "'":
                if char == "'" and index + 1 < len(line) and line[index + 1] == "'":
                    index += 1
                elif char == "'":
                    quote = None
            elif char in ("'", '"'):
                # Only open quote if at value start: after :, -, ,, [, {, or start of line (ignoring spaces)
                prev = index - 1
                while prev >= 0 and line[prev].isspace():
                    prev -= 1
                if prev < 0 or line[prev] in (":", "-", ",", "[", "{"):
                    quote = char
            elif char == "#" and (index == 0 or line[index - 1].isspace()):
                line = line[:index]
                break
            index += 1
        code_lines.append(line)
    return "\n".join(code_lines)


def write_grants(text):
    """Scopes granted `write` in the text, as block lines or inline mappings; `write-all` counts as a scope."""
    code = _strip_yaml_comments(text)
    return _WRITE_GRANT.findall(code) + ["write-all"] * len(_WRITE_ALL.findall(code))


def _scalar(text):
    """Value of a one-line YAML string: plain, single quoted or double quoted."""
    text = text.strip()
    if text[:1] == "'" and re.fullmatch(r"'(?:[^']|'')*'", text):
        return text[1:-1].replace("''", "'")
    if text[:1] == '"' and re.fullmatch(r'"[^"\\]*"', text):
        return text[1:-1]
    # A plain scalar never starts with one of these, so anchors, tags, blocks and escapes stop here.
    if not text or text[0] in "'\"&*!|>%@`{}[]," or ": " in text or text.endswith(":"):
        raise ValueError(f"unsupported YAML string: {text}")
    return text


def _flow_items(text):
    """Entries of a flow sequence, `[a, "b, c", 'd']`."""
    inner = re.fullmatch(r"\[(.*)\]", text.strip(), re.S)
    if not inner:
        raise ValueError(f"unsupported YAML sequence: {text}")
    parts = re.findall(r"""\s*("[^"]*"|'(?:[^']|'')*'|[^,"']+)\s*(?:,|$)""", inner[1])
    if re.sub(r"\s|,", "", inner[1]) != re.sub(r"\s|,", "", "".join(parts)):
        raise ValueError(f"unsupported YAML sequence: {text}")
    return [_scalar(part) for part in parts if part.strip()]


def _indent(line):
    return len(line) - len(line.lstrip(" "))


def trigger_paths(text):
    """`(event, key, entry)` of each `paths` and `paths-ignore` entry under `on:`, in any YAML list form.

    A form it cannot read raises ValueError, so no entry goes unchecked.
    """
    lines = [line for line in _strip_yaml_comments(text).splitlines() if line.strip()]
    start = next(at for at, line in enumerate(lines) if re.match(r"""["']?on["']?\s*:""", line))
    if lines[start].split(":", 1)[1].strip().startswith("{"):
        raise ValueError("unsupported YAML mapping in `on`")
    found, event, at = [], None, start + 1
    while at < len(lines) and lines[at].startswith(" "):
        line = lines[at]
        at += 1
        key = re.match(r"""( +)["']?([\w-]+)["']?\s*:(.*)$""", line)
        if not key:
            continue
        width, name, value = len(key[1]), key[2], key[3].strip()
        if width == _indent(lines[start + 1]):
            event, filters = name, _indent(lines[at]) if at < len(lines) else 0
        elif width != filters:
            continue  # Deeper than the filters of the event, such as an input named `paths`.
        if name not in ("paths", "paths-ignore"):
            if re.search(r"""[{,]\s*["']?paths""", value):
                raise ValueError(f"unsupported YAML mapping in `{name}`")
            continue
        if value:
            while value.count("[") > value.count("]") and at < len(lines):
                value += " " + lines[at].strip()
                at += 1
            entries = _flow_items(value)
        else:
            entries = []
            while at < len(lines) and _indent(lines[at]) >= width and lines[at].lstrip().startswith("- "):
                entries.append(_scalar(lines[at].lstrip()[2:]))
                at += 1
            # A line deeper than the key that is not an entry belongs to a form this reader does not know.
            if at < len(lines) and _indent(lines[at]) > width:
                raise ValueError(f"unsupported YAML sequence: {lines[at].strip()}")
        if not entries:
            raise ValueError(f"`{name}` without entries")
        found += [(event, name, entry) for entry in entries]
    return found


def path_pattern(entry):
    """Regular expression of a GitHub path filter entry."""
    out = ""
    for part in re.findall(r"\*\*/|\*\*|\\.|\[[^\]]+\]|.", entry.removeprefix("!")):
        if part in ("**/", "**", "*"):
            out += {"**/": "(?:.*/)?", "**": ".*", "*": "[^/]*"}[part]
        elif part in "?+" or part.startswith("["):
            out += part
        else:
            out += re.escape(part[-1])
    return re.compile(out)


def repository_files():
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT, capture_output=True, check=True,
    ).stdout.decode("utf-8")
    return [name for name in listed.split("\0") if name and (ROOT / name).exists()]


def missing_trigger_paths(text, files):
    """Entries of `trigger_paths` that match none of the files."""
    return [entry for _, _, entry in trigger_paths(text) if not any(map(path_pattern(entry).fullmatch, files))]


def _runs_on_develop(header):
    """Whether the workflow runs by itself on `develop`, the default branch: on a push to it or on a schedule."""
    on = _strip_yaml_comments(header)
    if re.search(r"(?m)^  schedule:", on):
        return True
    push = re.search(r"(?m)^  push:.*\n((?:    .*\n?)*)", on)
    if not push:
        return False
    branches = re.search(r"(?m)^    branches(-ignore)?:(.*(?:\n      .*)*)", push[1])
    if not branches:
        return "tags" not in push[1]
    listed = False
    for entry in re.findall(r"[^\s\[\],\"']+", branches[2]):
        if entry != "-" and path_pattern(entry).fullmatch("develop"):
            listed = not entry.startswith("!")
    return listed != bool(branches[1])


DEVELOP_SAVE = "${{ github.ref == 'refs/heads/develop' && github.event_name != 'pull_request' }}"


def unwritten_rust_caches(paths):
    """`(file, job, key)` of each Rust cache that is restored but that no run on `develop` saves."""
    restored, written = [], set()
    for path in paths:
        header, jobs = workflow_jobs(path)
        for name, job in jobs.items():
            code = _strip_yaml_comments(job)
            runner = re.search(r"(?m)^    runs-on: *(.+?) *$", code)
            for step in re.split(r"(?m)^ +- ", code)[1:]:
                if "Swatinem/rust-cache@" not in step:
                    continue
                inputs = dict(re.findall(r"(?m)^ +([\w-]+): *(.+?) *$", step))
                key = inputs.get("shared-key") or f"{name}/{inputs.get('key', '')}"
                cache = (runner and runner[1], key.strip("'\""))
                restored.append((path.name, name, cache))
                if inputs.get("save-if", "true").strip("'\"") in ("true", DEVELOP_SAVE) and _runs_on_develop(header):
                    written.add(cache)
    return [(file, job, cache[1]) for file, job, cache in restored if cache not in written]


def bash_path():
    bash = shutil.which("bash")
    if os.name == "nt":
        git_bash = Path(shutil.which("git")).resolve().parents[1] / "bin" / "bash.exe"
        if git_bash.is_file():
            bash = str(git_bash)
    return bash
