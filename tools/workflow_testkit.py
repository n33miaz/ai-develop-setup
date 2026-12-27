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

# The only lines accepted at each level: a key that GitHub documents, the name of a job, and any plain key of a job.
_TOP_LEVEL_KEY = re.compile(r"(name|run-name|on|permissions|env|defaults|concurrency|jobs):(?:[ \t]|$)")
_JOB_NAME = re.compile(r"([A-Za-z_][A-Za-z0-9_-]*):[ \t]*(?:$|(?<=[ \t])#)")
_JOB_KEY = re.compile(r"([A-Za-z_][A-Za-z0-9_-]*):(?:[ \t]|$)")


def workflow_files():
    return sorted(WORKFLOWS.glob("*.y*ml"))


def _sections(path, lines, key, width, inner):
    """Numbered lines of each key indented by `width`, by key and in order; None holds what comes before the first key.

    A line with less indent than `inner` that is not empty, a comment or a new `key` raises ValueError, and so does
    a deeper line before the first key.
    """
    sections = {None: []}
    name = None
    for number, line in lines:
        text = line.strip(" \t")
        if text and text[0] != "#" and (name is None or _indent(line) < inner):
            found = key.match(line, width) if _indent(line) == width else None
            if not found:
                raise ValueError(f"unsupported line in {path.name}:{number}: {line}")
            name = found[1]
            if name in sections:
                raise ValueError(f"repeated key in {path.name}:{number}: {line}")
            sections[name] = []
        sections[name].append((number, line))
    return sections


def workflow_jobs(path):
    """Top level of a workflow without `jobs`, and body of each job. A form it cannot read raises ValueError."""
    lines = path.read_text(encoding="utf-8-sig").removesuffix("\n").split("\n")
    top = _sections(path, enumerate(lines, 1), _TOP_LEVEL_KEY, 0, 1)
    if "jobs" not in top:
        raise ValueError(f"no top-level `jobs` in {path.name}")
    (number, first), *block = top.pop("jobs")
    jobs = _sections(path, block, _JOB_NAME, 2, 4)
    del jobs[None]
    if _strip_yaml_comments(first).strip() != "jobs:" or not jobs:
        raise ValueError(f"`jobs` is not a block of jobs in {path.name}:{number}: {first}")
    for _, *body in jobs.values():
        # The entries of a list may have the same indent as its key.
        _sections(path, [entry for entry in body if not entry[1].startswith("    - ")], _JOB_KEY, 4, 5)
    header = "\n".join(line for lines in top.values() for _, line in lines)
    return header, {name: "\n".join(line for _, line in body) for name, (_, *body) in jobs.items()}


def workflow_secrets():
    """Names of the secrets that the `${{ }}` expressions of each workflow read, by file name."""
    read = {}
    for path in workflow_files():
        code = " ".join(re.findall(r"\$\{\{(.*?)\}\}", _strip_yaml_comments(path.read_text(encoding="utf-8")), re.S))
        read[path.name] = set(re.findall(r"(?<![\w.'-])secrets(?:\.|\[\s*')(\w+)", code))
    return read


def workflow_events(text):
    """Events under `on:`, a block mapping. Another form raises ValueError."""
    return list(_mapping(_block(text, 0, "on")))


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


def _list_entries(lines, at, width, value):
    """Entries of the list under a key indented by `width`, and the line after it.

    `value` is the text after the key and `at` the next line. A form it cannot read raises ValueError.
    """
    if value:
        while value.count("[") > value.count("]") and at < len(lines):
            value += " " + lines[at].strip()
            at += 1
        return _flow_items(value), at
    entries = []
    while at < len(lines) and _indent(lines[at]) >= width and lines[at].lstrip().startswith("- "):
        entries.append(_scalar(lines[at].lstrip()[2:]))
        at += 1
    # A deeper line that is not an entry, or a dash alone in its line, belongs to a form this reader does not know.
    if at < len(lines) and (_indent(lines[at]) > width or lines[at].lstrip().startswith("-")):
        raise ValueError(f"unsupported YAML sequence: {lines[at].strip()}")
    return entries, at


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
        entries, at = _list_entries(lines, at, width, value)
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


def _block(text, width, name):
    """Value and deeper lines of a key indented by `width`, or None when the key is absent."""
    lines = [line for line in _strip_yaml_comments(text).splitlines() if line.strip()]
    for at, line in enumerate(lines):
        key = re.match(rf"""{" " * width}["']?{re.escape(name)}["']?\s*:(.*)$""", line)
        if key:
            end = at + 1
            while end < len(lines) and (_indent(lines[end]) > width or lines[end][width:].startswith("- ")):
                end += 1
            return key[1].strip(), lines[at + 1 : end]
    return None


def _push_reaches_develop(value, lines):
    """Whether a `push` trigger surely fires for every push to `develop`. Path filters leave some pushes out."""
    if value:
        return False
    filters, at = {}, 0
    while at < len(lines):
        key = re.match(r"""    ["']?([\w-]+)["']?\s*:(.*)$""", lines[at])
        if not key or key[1] not in ("branches", "branches-ignore", "tags", "tags-ignore"):
            return False
        filters[key[1]], at = _list_entries(lines, at + 1, 4, key[2].strip())
    if "branches-ignore" in filters:
        ignored = filters["branches-ignore"]
        # An exception with `!` is documented only for `branches`.
        return "branches" not in filters and not any(
            entry.startswith("!") or path_pattern(entry).fullmatch("develop") for entry in ignored
        )
    if "branches" not in filters:
        return not filters
    listed = False
    for entry in filters["branches"]:
        if path_pattern(entry).fullmatch("develop"):
            listed = not entry.startswith("!")
    return listed


def _starts_on_develop(header):
    """Whether a push to `develop`, the default branch, or a schedule surely starts the workflow there."""
    value, lines = _block(header, 0, "on") or ("", [])
    if value:
        return False
    triggers = "\n".join(lines)
    push = _block(triggers, 2, "push")
    try:
        return _block(triggers, 2, "schedule") is not None or bool(push and _push_reaches_develop(*push))
    except ValueError:
        return False


def _mapping(block):
    """Texts of a block mapping, by key. None stands for a value that `_scalar` cannot read or that takes more lines."""
    value, lines = block or ("", [])
    if value:
        raise ValueError(f"unsupported YAML mapping: {value}")
    values, name = {}, None
    for line in lines:
        if _indent(line) > _indent(lines[0]):
            values[name] = None
            continue
        key = re.match(r"""\s*["']?([\w-]+)["']?\s*:(.*)$""", line)
        if not key:
            raise ValueError(f"unsupported YAML mapping: {line.strip()}")
        name = key[1]
        try:
            values[name] = _scalar(key[2])
        except ValueError:
            values[name] = None
    return values


# Condition of an event on `develop` that is not a pull request.
_ON_DEVELOP = "github.ref == 'refs/heads/develop' && github.event_name != 'pull_request'"
DEVELOP_SAVE = f"${{{{ {_ON_DEVELOP} }}}}"
_OPEN_PULL_REQUEST = "github.event.pull_request.state != 'closed'"


def _output_holds_on_develop(changes, condition):
    """Whether the condition reads an output of the job `changes` whose text alone proves the answer on `develop`."""
    chosen = re.fullmatch(r"needs\.changes\.outputs\.([\w-]+) == 'true'", condition)
    if chosen:
        name, proof = chosen[1], f"${{{{ {_ON_DEVELOP} && 'true' || steps.filter.outputs.{chosen[1]} }}}}"
    elif condition == "needs.changes.outputs.reuse != 'true'":
        name, proof = "reuse", "${{ github.event_name == 'pull_request' && steps.reuse.outputs.reuse }}"
    else:
        return False
    try:
        return _mapping(_block(changes, 4, "outputs")).get(name) == proof
    except ValueError:
        return False


def _job_runs_on_develop(jobs, name, seen=()):
    """Whether the job surely runs when the workflow starts on `develop`: known condition, and so its `needs`."""
    if name not in jobs or name in seen:
        return False
    needs, condition = _block(jobs[name], 4, "needs"), _block(jobs[name], 4, "if")
    needed = []
    if needs:
        try:
            single = needs[0] and not needs[0].startswith("[")
            needed = [_scalar(needs[0])] if single else _list_entries(needs[1], 0, 4, needs[0])[0]
        except ValueError:
            return False
    if condition and condition != (_OPEN_PULL_REQUEST, []):
        if condition[1] or "changes" not in needed or not _output_holds_on_develop(jobs.get("changes", ""), condition[0]):
            return False
    return all(_job_runs_on_develop(jobs, other, (*seen, name)) for other in needed)


def _job_steps(job):
    """Text of each step of the job, with the dash replaced by a space, and the indent of its keys."""
    value, lines = _block(job, 4, "steps") or ("", [])
    if value:
        raise ValueError(f"unsupported YAML sequence in `steps`: {value}")
    dash = _indent(lines[0]) if lines else 0
    steps = []
    for line in lines:
        if line.startswith(" " * dash + "- "):
            steps.append([])
            line = line.replace("-", " ", 1)
        elif _indent(line) <= dash:
            raise ValueError(f"unsupported step: {line.strip()}")
        steps[-1].append(line)
    return [("\n".join(step), _indent(step[0])) for step in steps]


def _step_action(step, width):
    """Action that the step calls, or None for a command. A step that shows neither raises ValueError."""
    uses = _block(step, width, "uses")
    if uses and not uses[1]:
        return _scalar(uses[0])
    if uses or not _block(step, width, "run"):
        raise ValueError(f"unsupported step: {step.strip()}")
    return None


def _rust_cache_inputs(step, width):
    """Inputs of a Rust cache step. A form or an input that this check does not know raises ValueError."""
    value, lines = _block(step, width, "with") or ("", [])
    if value:
        raise ValueError(f"unsupported Rust cache step: {step.strip()}")
    inputs, at = {}, 0
    while at < len(lines):
        inner = _indent(lines[0])
        key = re.match(rf"""{" " * inner}["']?([\w-]+)["']?\s*:(.*)$""", lines[at])
        if not key or key[1] not in ("shared-key", "key", "save-if", "workspaces"):
            raise ValueError(f"unsupported Rust cache input: {lines[at].strip()}")
        text, at = key[2].strip(), at + 1
        if key[1] == "workspaces" and text in ("|", "|-"):
            body = []
            while at < len(lines) and _indent(lines[at]) > inner:
                body.append(lines[at].strip())
                at += 1
            inputs[key[1]] = "\n".join(body)
        else:
            # The action drops the spaces at the ends.
            inputs[key[1]] = _scalar(text).strip()
    return inputs


# The action puts in the key every variable with a name that starts like this.
_RUST_KEY_VARIABLES = ("CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST")


def _rust_cache_key(header, name, job, step, width):
    """Every part that the workflow gives to the key of a Rust cache. A part it cannot read raises ValueError."""
    inputs = _rust_cache_inputs(step, width)
    runner = _block(job, 4, "runs-on")
    # A container brings its own toolchain.
    if not runner or runner[1] or _block(job, 4, "container"):
        raise ValueError(f"unsupported runner of a Rust cache in `{name}`")
    variables = {}
    for block in (_block(header, 0, "env"), _block(job, 4, "env"), _block(step, width, "env")):
        variables.update(_mapping(block))
    variables = {key: value for key, value in variables.items() if key.startswith(_RUST_KEY_VARIABLES) and value != ""}
    parts = (
        inputs.get("shared-key") or "-".join(filter(None, (inputs.get("key"), name))), _scalar(runner[0]),
        _step_action(step, width).lower(), inputs.get("workspaces") or ".", *variables.values(),
    )
    # The same expression may have another value in another job or event.
    if any(part is None or "${{" in part for part in parts):
        raise ValueError(f"unsupported part of the key of a Rust cache in `{name}`")
    return (*parts[:4], frozenset(variables.items())), inputs


def unwritten_rust_caches(paths):
    """`(file, job, key)` of each Rust cache that is restored but that no run on `develop` surely saves.

    A step it cannot read raises ValueError, so no cache goes unchecked.
    """
    restored, written = [], set()
    for path in paths:
        header, jobs = workflow_jobs(path)
        for name, job in jobs.items():
            code = _strip_yaml_comments(job)
            for step, width in _job_steps(code):
                # GitHub finds the action in any case.
                if not (_step_action(step, width) or "").lower().startswith("swatinem/rust-cache@"):
                    continue
                cache, inputs = _rust_cache_key(header, name, code, step, width)
                restored.append((path.name, name, cache))
                saves = not _block(step, width, "if") and inputs.get("save-if", "true") in ("true", DEVELOP_SAVE)
                if saves and _starts_on_develop(header) and _job_runs_on_develop(jobs, name):
                    written.add(cache)
    return [(file, job, cache[0]) for file, job, cache in restored if cache not in written]


def bash_path():
    bash = shutil.which("bash")
    if os.name == "nt":
        git_bash = Path(shutil.which("git")).resolve().parents[1] / "bin" / "bash.exe"
        if git_bash.is_file():
            bash = str(git_bash)
    return bash
