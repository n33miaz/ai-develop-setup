"""Helpers shared by the tests that read or run the GitHub workflow files."""

import os
import re
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"

_WRITE_GRANT = re.compile(r"""(?<![\w-])["']?([\w-]+)["']?[ \t]*:[ \t]*["']?write(?![\w-])""")
_WRITE_ALL = re.compile(r"(?<![\w-])write-all(?![\w-])")


def workflow_files():
    return sorted(WORKFLOWS.glob("*.yml"))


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


def bash_path():
    bash = shutil.which("bash")
    if os.name == "nt":
        git_bash = Path(shutil.which("git")).resolve().parents[1] / "bin" / "bash.exe"
        if git_bash.is_file():
            bash = str(git_bash)
    return bash
