import contextlib
import copy
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import token_report  # noqa: E402

LIMIT_TEXT = "You've hit your limit. Usage limit reached, resets at 3pm"


def config(**scan):
    cfg = copy.deepcopy(token_report.load_config())
    cfg["scan"].update(scan)
    return cfg


def usage(inp=0, read=0, w5=0, w1=0, out=0):
    return {
        "input_tokens": inp,
        "cache_read_input_tokens": read,
        "cache_creation_input_tokens": w5 + w1,
        "cache_creation": {"ephemeral_5m_input_tokens": w5, "ephemeral_1h_input_tokens": w1},
        "output_tokens": out,
    }


def assistant(sid, mid, use, **extra):
    record = {"type": "assistant", "sessionId": sid, "uuid": "u-" + mid,
              "message": {"id": mid, "usage": use, "content": [{"type": "text", "text": "ok"}]}}
    record.update(extra)
    return record


def limit_record(sid, mid):
    return {"type": "assistant", "sessionId": sid, "uuid": "u-" + mid, "isApiErrorMessage": True,
            "message": {"id": mid, "usage": usage(), "content": [{"type": "text", "text": LIMIT_TEXT}]}}


def tool_result(sid, uuid, content):
    return {"type": "user", "sessionId": sid, "uuid": uuid,
            "message": {"content": [{"type": "tool_result", "content": content}]}}


class Base(unittest.TestCase):
    def setUp(self):
        holder = tempfile.TemporaryDirectory(prefix="token-report-test-")
        self.addCleanup(holder.cleanup)
        self.tmp = holder.name

    def write(self, rel, records):
        path = Path(self.tmp) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("\n".join(json.dumps(r) for r in records) + "\n", encoding="utf-8")
        return path

    def claude(self, roots=("p1",), cfg=None):
        return token_report.run([str(Path(self.tmp) / r) for r in roots], [], cfg or config())

    def codex(self, roots=("c1",), cfg=None):
        return token_report.run([], [str(Path(self.tmp) / r) for r in roots], cfg or config())


class ClaudeTests(Base):
    def test_duplicated_session_in_second_profile_counts_once(self):
        records = [assistant("s1", "m1", usage(inp=10, read=1000, out=5)),
                   assistant("s1", "m2", usage(inp=20, read=2000, out=7))]
        self.write("p1/projects/a/s1.jsonl", records)
        self.write("p2/projects/a/s1.jsonl", records)
        once = self.claude(("p1",))
        twice = self.claude(("p1", "p2"))
        self.assertEqual(once, twice)
        self.assertEqual(twice["types"]["interactive"]["sessions"], 1)

    def test_resumed_copy_with_new_session_id_does_not_double_count(self):
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=10))])
        self.write("p2/projects/a/s2.jsonl", [assistant("s2", "m1", usage(inp=10))])
        report = self.claude(("p1", "p2"))
        self.assertEqual(report["types"]["interactive"]["weighted_tokens"], 10)
        self.assertEqual(report["types"]["interactive"]["sessions"], 1)

    def test_streamed_message_keeps_the_final_usage(self):
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=5, out=1)),
                                              assistant("s1", "m1", usage(inp=5, out=40))])
        row = self.claude()["types"]["interactive"]
        self.assertEqual(row["weighted_tokens"], 5 + 40 * 5)

    def test_weights_are_parameters(self):
        self.write("p1/projects/a/s1.jsonl",
                   [assistant("s1", "m1", usage(inp=100, read=1000, w5=200, w1=300, out=10))])
        default = self.claude()["types"]["interactive"]["weighted_tokens"]
        self.assertEqual(default, 100 + 100 + 250 + 600 + 50)
        cfg = config()
        cfg["weights"].update(input=2.0, cache_read={"default": 1.0}, cache_write_5m=0.0, cache_write_1h=0.0, output=0.0)
        self.assertEqual(self.claude(cfg=cfg)["types"]["interactive"]["weighted_tokens"], 1200)

    def test_scalar_cache_read_weight_applies_to_every_model(self):
        rec = assistant("s1", "m1", usage(read=1000))
        rec["message"]["model"] = "claude-opus-5-5"
        self.write("p1/projects/a/s1.jsonl", [rec, assistant("s1", "m2", usage(read=1000))])
        cfg = config()
        cfg["weights"]["cache_read"] = 0.5
        self.assertEqual(self.claude(cfg=cfg)["types"]["interactive"]["weighted_tokens"], 1000)

    def test_cache_read_weight_follows_the_model_of_each_request(self):
        def with_model(sid, mid, model, **kw):
            rec = assistant(sid, mid, usage(**kw))
            rec["message"]["model"] = model
            return rec

        self.write("p1/projects/a/s1.jsonl", [
            with_model("s1", "m1", "claude-opus-5-5", read=1000, inp=10),
            with_model("s1", "m2", "claude-haiku-5-5", read=1000, w1=100, out=2),
            with_model("s1", "m3", "claude-fable-5-2", read=4000),
            with_model("s1", "m4", "other-model", read=1000),
        ])
        row = self.claude()["types"]["interactive"]
        self.assertEqual(row["weighted_tokens"], 10 + 50 + 100 + 200 + 10 + 100 + 100)
        self.assertEqual(row["raw_tokens"], {"input": 10, "cache_write_5m": 0,
                                             "cache_write_1h": 100, "cache_read": 7000, "output": 2})
        out = token_report.render(self.claude(), config())
        self.assertIn("write_1h", out)
        self.assertIn("7000", out)

    def test_cache_creation_without_split_counts_as_five_minute_writes(self):
        use = {"input_tokens": 0, "cache_creation_input_tokens": 400, "output_tokens": 0}
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", use)])
        self.assertEqual(self.claude()["types"]["interactive"]["weighted_tokens"], 500)

    def test_session_types(self):
        self.write("p1/projects/a/chat.jsonl", [assistant("chat", "m1", usage(inp=1), entrypoint="cli")])
        self.write("p1/projects/a/head.jsonl",
                   [assistant("head", "m2", usage(inp=1), entrypoint="sdk-cli", cwd="C:\\work\\app")])
        self.write("p1/projects/a/exec.jsonl",
                   [assistant("exec", "m3", usage(inp=1), entrypoint="sdk-cli", cwd="C:\\dev\\app-wt\\feature")])
        self.write("p1/projects/a/s/subagents/agent-1.jsonl",
                   [assistant("chat", "m4", usage(inp=1), isSidechain=True, agentId="a1", entrypoint="cli")])
        types = self.claude()["types"]
        for name in ("interactive", "headless", "executor", "subagent"):
            self.assertEqual(types[name]["sessions"], 1, name)

    def test_context_metrics(self):
        self.write("p1/projects/a/s1.jsonl", [
            assistant("s1", "m1", usage(inp=10, read=100, w5=40)),
            assistant("s1", "m2", usage(inp=10, read=900, w1=80)),
        ])
        row = self.claude()["types"]["interactive"]
        self.assertEqual(row["median_initial_context"], 150)
        self.assertEqual(row["max_context"], 990)

    def test_limit_end_and_exhausted_window_launch(self):
        self.write("p1/projects/a/ended.jsonl",
                   [assistant("ended", "m1", usage(inp=5)), limit_record("ended", "m2")])
        self.write("p1/projects/a/dead.jsonl", [limit_record("dead", "m3")])
        report = self.claude()
        self.assertEqual(report["types"]["interactive"]["ended_by_limit"], 2)
        self.assertEqual(report["types"]["interactive"]["sessions"], 2)
        self.assertEqual([f["session"] for f in report["flags"]["exhausted_window"]], ["claude:dead"])

    def test_ordinary_error_text_is_not_a_limit(self):
        record = limit_record("s1", "m1")
        record["message"]["content"][0]["text"] = "API Error: overloaded"
        self.write("p1/projects/a/s1.jsonl", [record])
        report = self.claude()
        self.assertEqual(report["types"]["interactive"]["ended_by_limit"], 0)
        self.assertEqual(report["flags"]["exhausted_window"], [])

    def test_big_tool_outputs_counted_for_text_and_list_content(self):
        self.write("p1/projects/a/s1.jsonl", [
            assistant("s1", "m1", usage(inp=1)),
            tool_result("s1", "t1", "x" * 20001),
            tool_result("s1", "t2", [{"type": "text", "text": "y" * 15000}, {"type": "text", "text": "z" * 6000}]),
            tool_result("s1", "t3", "x" * 20000),
        ])
        self.assertEqual(self.claude()["types"]["interactive"]["big_tool_outputs"], 2)

    def test_flags_use_thresholds(self):
        self.write("p1/projects/a/big.jsonl", [assistant("big", "m1", usage(inp=300000))])
        self.write("p1/projects/a/small.jsonl", [assistant("small", "m2", usage(inp=1000))])
        report = self.claude()
        self.assertEqual(report["flags"]["large_chats"], [{"session": "claude:big", "max_context": 300000}])
        self.assertEqual([f["session"] for f in report["flags"]["large_initial"]], ["claude:big"])
        cfg = config()
        cfg["thresholds"].update(chat_context=500, initial_context=500)
        flags = self.claude(cfg=cfg)["flags"]
        self.assertEqual(len(flags["large_chats"]), 2)
        self.assertEqual(len(flags["large_initial"]), 2)

    def test_large_chat_flag_ignores_non_interactive_sessions(self):
        self.write("p1/projects/a/h.jsonl", [assistant("h", "m1", usage(inp=900000), entrypoint="sdk-cli")])
        self.assertEqual(self.claude()["flags"]["large_chats"], [])

    def test_malformed_lines_are_skipped(self):
        path = self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=7))])
        with open(path, "a", encoding="utf-8") as fh:
            fh.write("not json\n[1,2]\n")
        self.assertEqual(self.claude()["types"]["interactive"]["weighted_tokens"], 7)


class DenyAndSafetyTests(Base):
    def test_deny_list_skips_folders(self):
        self.write("p1/projects/C--dev-corp-app/s1.jsonl", [assistant("s1", "m1", usage(inp=1))])
        self.write("p1/projects/C--dev-open-app/s2.jsonl", [assistant("s2", "m2", usage(inp=1))])
        for entry in ("C:\\dev\\corp", "C--dev-corp-app", "C--dev-corp"):
            report = self.claude(cfg=config(deny_folders=[entry]))
            self.assertEqual(report["types"]["interactive"]["sessions"], 1, entry)
        self.assertEqual(self.claude()["types"]["interactive"]["sessions"], 2)

    def test_credential_like_files_are_never_opened(self):
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=1))])
        self.write("p1/projects/a/credentials.jsonl", [assistant("leak", "m9", usage(inp=99))])
        self.write("p1/.credentials.json", [{"token": "secret"}])
        opened = []
        real_open = token_report.read_lines

        def spy(path):
            opened.append(os.path.basename(path))
            return real_open(path)

        token_report.read_lines = spy
        try:
            report = self.claude()
        finally:
            token_report.read_lines = real_open
        self.assertEqual(opened, ["s1.jsonl"])
        self.assertEqual(report["types"]["interactive"]["weighted_tokens"], 1)

    def test_symlink_to_same_folder_counts_once(self):
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=3))])
        link = Path(self.tmp) / "p2"
        try:
            os.symlink(Path(self.tmp) / "p1", link, target_is_directory=True)
        except (OSError, NotImplementedError):
            if sys.platform != "win32":
                self.skipTest("symlinks not permitted")
            made = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(Path(self.tmp) / "p1")],
                                  capture_output=True)
            if made.returncode != 0:
                self.skipTest("junctions not permitted")
        report = self.claude(("p1", "p2"))
        self.assertEqual(report["types"]["interactive"]["weighted_tokens"], 3)


def codex_meta(sid, **payload):
    base = {"id": sid, "cwd": "C:\\work\\app", "originator": "codex_cli_rs", "source": "cli"}
    base.update(payload)
    return {"type": "session_meta", "payload": base}


def token_count(total_in, cached, out, last_in):
    return {"type": "event_msg", "payload": {"type": "token_count", "info": {
        "total_token_usage": {"input_tokens": total_in, "cached_input_tokens": cached,
                              "output_tokens": out, "total_tokens": total_in + out},
        "last_token_usage": {"input_tokens": last_in}}}}


class CodexTests(Base):
    def test_uses_last_cumulative_total(self):
        self.write("c1/sessions/2026/s.jsonl", [
            codex_meta("cx1"),
            {"type": "event_msg", "payload": {"type": "token_count", "info": None}},
            token_count(100, 40, 10, 100),
            token_count(300, 200, 30, 220),
        ])
        row = self.codex()["types"]["interactive"]
        self.assertEqual(row["sessions"], 1)
        self.assertEqual(row["weighted_tokens"], 100 + 20 + 150)
        self.assertEqual(row["median_initial_context"], 100)
        self.assertEqual(row["max_context"], 220)

    def test_duplicate_in_second_profile_and_headless_types(self):
        records = [codex_meta("cx2", originator="codex_exec", source="exec"), token_count(10, 0, 1, 10)]
        self.write("c1/sessions/a.jsonl", records)
        self.write("c2/sessions/a.jsonl", records)
        self.write("c1/sessions/b.jsonl", [
            codex_meta("cx3", originator="codex_exec", cwd="C:\\dev\\app-wt\\x"), token_count(10, 0, 1, 10)])
        types = self.codex(("c1", "c2"))["types"]
        self.assertEqual(types["headless"]["sessions"], 1)
        self.assertEqual(types["executor"]["sessions"], 1)

    def test_log_without_token_count_is_ignored(self):
        self.write("c1/sessions/a.jsonl", [codex_meta("cx4")])
        self.assertEqual(self.codex()["types"]["interactive"]["sessions"], 0)


class CliTests(Base):
    def test_defaults_file_is_complete(self):
        cfg = token_report.load_config()
        self.assertEqual(set(cfg["weights"]),
                         {"input", "cache_read", "cache_write_5m", "cache_write_1h", "output"})
        self.assertEqual(cfg["thresholds"]["chat_context"], 250000)
        self.assertEqual(cfg["thresholds"]["tool_output_chars"], 20000)

    def run_cli(self, *args):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = token_report.main(list(args))
        return code, buf.getvalue()

    def test_json_and_text_output_and_threshold_override(self):
        self.write("p1/projects/a/s1.jsonl", [assistant("s1", "m1", usage(inp=2000))])
        root = str(Path(self.tmp) / "p1")
        empty = str(Path(self.tmp) / "none")
        code, out = self.run_cli("--claude-root", root, "--codex-root", empty, "--json",
                                 "--context-threshold", "1000")
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out)["flags"]["large_chats"][0]["max_context"], 2000)
        code, out = self.run_cli("--claude-root", root, "--codex-root", empty)
        self.assertIn("interactive", out)
        self.assertIn("exhausted window: 0", out)


if __name__ == "__main__":
    unittest.main()
