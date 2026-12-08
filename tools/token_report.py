"""Token report from local session logs.

Reads only the usage fields of Claude Code `projects/**/*.jsonl` and the `token_count`
events of Codex `sessions/**/*.jsonl`. Messages are de-duplicated by message id, so a
session copied to a second profile folder (or reached through a junction) counts once.
Credential files are never opened. Parameters live in `defaults/token-report.toml`.

  python tools/token_report.py [--claude-root DIR]... [--codex-root DIR]... [--json]
"""

import argparse
import json
import os
import re
import statistics
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "defaults" / "token-report.toml"
TYPES = ("interactive", "headless", "executor", "subagent")
CREDENTIAL_NAME = re.compile(r"(credential|auth|token|secret|keychain|\.env)", re.I)
CODEX_FIELDS = ("input_tokens", "cached_input_tokens", "output_tokens", "total_tokens")


def load_config(path=CONFIG):
    with open(path, "rb") as fh:
        return tomllib.load(fh)


def norm(value):
    return str(value).replace("\\", "/").lower()


def encode_folder(value):
    return re.sub(r"[^a-z0-9]", "-", str(value).lower())


def is_denied(path, deny):
    if not deny:
        return False
    text = norm(path)
    parts = [p for p in text.split("/") if p]
    for entry in deny:
        flat = norm(entry).rstrip("/")
        if not flat:
            continue
        if text == flat or text.startswith(flat + "/"):
            return True
        if "/" not in flat and any(p == flat for p in parts):
            return True
        coded = encode_folder(entry).rstrip("-")
        if len(coded) > 2 and any(p == coded or p.startswith(coded + "-") for p in parts):
            return True
    return False


def find_logs(base, deny):
    """Yield each real `.jsonl` file once under `base`, skipping denied and credential-like names."""
    seen_dirs = set()
    for folder, dirs, files in os.walk(base, followlinks=True):
        real = os.path.realpath(folder)
        if real in seen_dirs or is_denied(folder, deny):
            dirs[:] = []
            continue
        seen_dirs.add(real)
        dirs[:] = sorted(d for d in dirs if not is_denied(os.path.join(folder, d), deny))
        for name in sorted(files):
            if name.endswith(".jsonl") and not CREDENTIAL_NAME.search(name):
                yield os.path.join(folder, name)


def read_lines(path):
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if isinstance(record, dict):
                yield record


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(
            item.get("text", "") if isinstance(item, dict) else str(item) for item in content
        )
    return ""


def as_int(value):
    return value if isinstance(value, int) and not isinstance(value, bool) and value >= 0 else 0


def split_usage(usage):
    cache = usage.get("cache_creation")
    cache = cache if isinstance(cache, dict) else {}
    write_1h = as_int(cache.get("ephemeral_1h_input_tokens"))
    write_5m = as_int(cache.get("ephemeral_5m_input_tokens"))
    total = as_int(usage.get("cache_creation_input_tokens"))
    write_5m += max(0, total - write_1h - write_5m)
    return {
        "input": as_int(usage.get("input_tokens")),
        "cache_read": as_int(usage.get("cache_read_input_tokens")),
        "cache_write_5m": write_5m,
        "cache_write_1h": write_1h,
        "output": as_int(usage.get("output_tokens")),
    }


RAW = ("input", "cache_write_5m", "cache_write_1h", "cache_read", "output")


def read_weight(model, table):
    """Cache-read weight of the first pattern contained in the model name, else `default`."""
    if not isinstance(table, dict):
        return table
    name = str(model or "").lower()
    for pattern, value in table.items():
        if pattern != "default" and pattern.lower() in name:
            return value
    return table["default"]


def weighted(parts, weights, model=None):
    total = 0.0
    for key, weight in weights.items():
        if key == "cache_read":
            weight = read_weight(model, weight)
        total += parts[key] * weight
    return total


def context_of(parts):
    return parts["input"] + parts["cache_read"] + parts["cache_write_5m"] + parts["cache_write_1h"]


class Session:
    def __init__(self, kind, tool):
        self.kind = kind
        self.tool = tool
        self.messages = {}
        self.models = {}
        self.first_is_limit = None
        self.last_is_limit = False
        self.big_outputs = 0
        self.owned = False

    def add_message(self, key, parts, model=None):
        if model:
            self.models[key] = model
        current = self.messages.get(key)
        if current is None:
            self.messages[key] = dict(parts)
        else:
            for name, value in parts.items():
                current[name] = max(current[name], value)

    def note_assistant(self, is_limit):
        if self.first_is_limit is None:
            self.first_is_limit = is_limit
        self.last_is_limit = is_limit


def classify_claude(record, config):
    scan = config["scan"]
    if record.get("isSidechain"):
        return "subagent"
    headless = record.get("entrypoint") in scan["headless_entrypoints"]
    if not headless:
        return "interactive"
    cwd = norm(record.get("cwd", "")).rstrip("/") + "/"
    return "executor" if any(m in cwd for m in scan["worktree_markers"]) else "headless"


def scan_claude(paths, config, sessions, seen):
    limits = [p.lower() for p in config["scan"]["limit_patterns"]]
    big = config["thresholds"]["tool_output_chars"]
    for path in paths:
        for record in read_lines(path):
            rtype = record.get("type")
            sid = record.get("sessionId")
            if not sid or rtype not in ("assistant", "user"):
                continue
            unit = (
                "claude",
                sid,
                record.get("agentId", "") if record.get("isSidechain") else "",
            )
            message = record.get("message")
            message = message if isinstance(message, dict) else {}
            key = message.get("id") or record.get("uuid")
            if rtype == "assistant":
                if not key:
                    continue
                key = ("m", key)
                streaming = key in seen and seen[key] == unit
                if key in seen and not streaming:
                    continue
                seen[key] = unit
                session = sessions.get(unit)
                if session is None:
                    session = sessions[unit] = Session(classify_claude(record, config), "claude")
                body = text_of(message.get("content")).lower()
                is_limit = bool(record.get("isApiErrorMessage")) and any(p in body for p in limits)
                session.owned = True
                session.note_assistant(is_limit)
                usage = message.get("usage")
                if isinstance(usage, dict) and not is_limit:
                    session.add_message(key, split_usage(usage), message.get("model"))
            else:
                uuid = record.get("uuid")
                if not uuid or ("u", uuid) in seen:
                    continue
                content = message.get("content")
                if not isinstance(content, list):
                    continue
                for item in content:
                    if isinstance(item, dict) and item.get("type") == "tool_result":
                        if len(text_of(item.get("content"))) > big:
                            seen[("u", uuid)] = unit
                            session = sessions.get(unit)
                            if session is None:
                                session = sessions[unit] = Session(
                                    classify_claude(record, config), "claude"
                                )
                            session.owned = True
                            session.big_outputs += 1


def scan_codex(paths, config, sessions, seen):
    markers = config["scan"]["worktree_markers"]
    for path in paths:
        sid = None
        kind = "interactive"
        last_total = None
        contexts = []
        for record in read_lines(path):
            payload = record.get("payload")
            if not isinstance(payload, dict):
                continue
            if record.get("type") == "session_meta":
                sid = payload.get("id")
                origin = norm(payload.get("originator", "")) + " " + norm(payload.get("source", ""))
                if "exec" in origin:
                    cwd = norm(payload.get("cwd", "")).rstrip("/") + "/"
                    kind = "executor" if any(m in cwd for m in markers) else "headless"
            elif payload.get("type") == "token_count" and isinstance(payload.get("info"), dict):
                info = payload["info"]
                total = info.get("total_token_usage")
                if isinstance(total, dict):
                    last_total = total
                last = info.get("last_token_usage")
                if isinstance(last, dict):
                    contexts.append(as_int(last.get("input_tokens")))
        sid = sid or "file:" + os.path.realpath(path)
        unit = ("codex", sid, "")
        if unit in seen or last_total is None:
            continue
        seen[unit] = unit
        cached = min(as_int(last_total.get("cached_input_tokens")), as_int(last_total.get("input_tokens")))
        parts = {
            "input": as_int(last_total.get("input_tokens")) - cached,
            "cache_read": cached,
            "cache_write_5m": 0,
            "cache_write_1h": 0,
            "output": as_int(last_total.get("output_tokens")),
        }
        session = Session(kind, "codex")
        session.owned = True
        session.add_message(("total",), parts)
        session.contexts = contexts
        sessions[unit] = session


def session_contexts(session):
    explicit = getattr(session, "contexts", None)
    if explicit is not None:
        return explicit
    return [context_of(p) for p in session.messages.values()]


def build_report(sessions, config):
    weights = config["weights"]
    chat_limit = config["thresholds"]["chat_context"]
    initial_limit = config["thresholds"]["initial_context"]
    rows = {t: {"sessions": 0, "weighted_tokens": 0.0, "initial": [], "max_context": 0,
                "ended_by_limit": 0, "big_tool_outputs": 0,
                "raw_tokens": dict.fromkeys(RAW, 0)} for t in TYPES}
    flags = {"large_chats": [], "exhausted_window": [], "large_initial": []}
    for unit, session in sorted(sessions.items()):
        if not session.owned:
            continue
        row = rows[session.kind]
        row["sessions"] += 1
        for key, parts in session.messages.items():
            row["weighted_tokens"] += weighted(parts, weights, session.models.get(key))
            for name in RAW:
                row["raw_tokens"][name] += parts[name]
        contexts = session_contexts(session)
        initial = contexts[0] if contexts else 0
        peak = max(contexts, default=0)
        if contexts:
            row["initial"].append(initial)
        row["max_context"] = max(row["max_context"], peak)
        row["ended_by_limit"] += 1 if session.last_is_limit else 0
        row["big_tool_outputs"] += session.big_outputs
        label = "%s:%s" % (session.tool, unit[1][:8])
        if session.kind == "interactive" and peak > chat_limit:
            flags["large_chats"].append({"session": label, "max_context": peak})
        if session.first_is_limit:
            flags["exhausted_window"].append({"session": label, "type": session.kind})
        if initial > initial_limit:
            flags["large_initial"].append(
                {"session": label, "type": session.kind, "initial_context": initial}
            )
    types = {}
    for name, row in rows.items():
        initial = row.pop("initial")
        row["median_initial_context"] = int(statistics.median(initial)) if initial else 0
        row["weighted_tokens"] = round(row["weighted_tokens"])
        types[name] = row
    return {"types": types, "flags": flags}


def render(report, config):
    head = ["type", "sessions", "weighted", "input", "write_5m", "write_1h", "read", "output",
            "median_init", "max_ctx", "limit_end", "big_out"]
    lines = [head]
    for name, r in report["types"].items():
        raw = r["raw_tokens"]
        lines.append([name, r["sessions"], r["weighted_tokens"], raw["input"],
                      raw["cache_write_5m"], raw["cache_write_1h"], raw["cache_read"],
                      raw["output"], r["median_initial_context"], r["max_context"], r["ended_by_limit"], r["big_tool_outputs"]])
    widths = [max(len(str(row[i])) for row in lines) for i in range(len(head))]
    out = ["  ".join(str(c).rjust(w) for c, w in zip(row, widths)) for row in lines]
    t = config["thresholds"]
    flags = report["flags"]
    out.append("")
    out.append("chats above %d tokens of context: %d" % (t["chat_context"], len(flags["large_chats"])))
    for f in flags["large_chats"]:
        out.append("  %s  max_context=%d" % (f["session"], f["max_context"]))
    out.append("sessions launched into an exhausted window: %d" % len(flags["exhausted_window"]))
    for f in flags["exhausted_window"]:
        out.append("  %s  %s" % (f["session"], f["type"]))
    out.append("initial context above %d tokens: %d" % (t["initial_context"], len(flags["large_initial"])))
    for f in flags["large_initial"]:
        out.append("  %s  %s  initial_context=%d" % (f["session"], f["type"], f["initial_context"]))
    return "\n".join(out)


def run(claude_roots, codex_roots, config):
    deny = config["scan"]["deny_folders"]
    sessions, seen, done = {}, {}, set()

    def files(roots, sub):
        for root in roots:
            base = os.path.join(root, sub)
            if not os.path.isdir(base) or is_denied(base, deny):
                continue
            for path in find_logs(base, deny):
                real = os.path.realpath(path)
                if real not in done:
                    done.add(real)
                    yield path

    scan_claude(files(claude_roots, "projects"), config, sessions, seen)
    scan_codex(files(codex_roots, "sessions"), config, sessions, seen)
    return build_report(sessions, config)


def default_roots(env, fallback, given):
    if given:
        return given
    base = os.environ.get(env) or str(Path.home() / fallback)
    return [base]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--config", default=str(CONFIG))
    ap.add_argument("--claude-root", action="append", default=[])
    ap.add_argument("--codex-root", action="append", default=[])
    ap.add_argument("--deny", action="append", default=[])
    ap.add_argument("--context-threshold", type=int)
    ap.add_argument("--initial-context-threshold", type=int)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args(argv)
    config = load_config(args.config)
    config["scan"]["deny_folders"] = list(config["scan"]["deny_folders"]) + args.deny
    if args.context_threshold is not None:
        config["thresholds"]["chat_context"] = args.context_threshold
    if args.initial_context_threshold is not None:
        config["thresholds"]["initial_context"] = args.initial_context_threshold
    report = run(
        default_roots("CLAUDE_CONFIG_DIR", ".claude", args.claude_root),
        default_roots("CODEX_HOME", ".codex", args.codex_root),
        config,
    )
    print(json.dumps(report, indent=2) if args.json else render(report, config))
    return 0


if __name__ == "__main__":
    sys.exit(main())
