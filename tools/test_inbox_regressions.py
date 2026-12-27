"""Regressions in store rebuild, stale files and input validation."""

import json
import re
import unittest
from unittest import mock

import inbox
from inbox_testkit import InboxCase


class AuditRegressions(InboxCase):
    def test_rebuilt_store_does_not_reuse_marker_ids(self):
        self.write("# Owner tasks <!-- inbox-rev:5 -->\n\n- [ ] !normal two <!-- inbox:2 -->\n- [ ] !normal three <!-- inbox:3 -->\n")
        inbox.sync(self.config)
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        self.assertTrue(all(i["id"] > 3 for i in store["items"]))
        self.assertGreater(store["next_id"], 3)

    def test_headerless_file_keeps_new_task_matching_a_closed_one(self):
        self.write("renew cert\n")
        inbox.sync(self.config)
        ident = json.loads(self.paths["store"].read_text(encoding="utf-8"))["items"][0]["id"]
        inbox.finish(self.config, ident, "done")
        self.write("renew cert\n")
        inbox.sync(self.config)
        self.assertIn("renew cert", self.markdown())

    def test_stale_header_keeps_new_task_matching_a_closed_hand_written_one(self):
        self.add("base")
        stale = self.markdown()
        self.write(self.markdown() + "renew cert\n")
        inbox.sync(self.config)
        inbox.finish(self.config, 2, "done")
        self.write(stale + "renew cert\n")
        inbox.sync(self.config)
        self.assertIn("renew cert", self.markdown())

    def test_broken_config_and_store_are_refused_cleanly(self):
        folder = self.folder
        cases = {
            "[[[invalid": "not valid",
            "[sync]\nwrite_attempts = 0\n": "write_attempts",
            "[sync]\nmax_removed_lines = -1\n": "max_removed_lines",
            "[check]\ndenied_path_pattern = \"[unclosed\"\n": "denied_path_pattern",
        }
        base = (inbox.CONFIG).read_text(encoding="utf-8")
        for index, (patch, word) in enumerate(cases.items()):
            if patch.startswith("[["):
                text = patch
            else:
                section = patch.split("]")[0] + "]"
                key = patch.split("]\n")[1].split("=")[0].strip()
                text = re.sub(r"(?m)^%s = .*$" % key, patch.split("]\n")[1].rstrip(), base)
            path = folder / ("bad%d.toml" % index)
            path.write_text(text, encoding="utf-8")
            with self.assertRaises(inbox.InboxError, msg=word):
                inbox.load_config(path, overrides=self.paths)
        for bad in ('{"version": 1, "items": []}', '{"version": true, "revision": 0, "next_id": 1, "items": []}'):
            self.paths["store"].parent.mkdir(parents=True, exist_ok=True)
            self.paths["store"].write_text(bad, encoding="utf-8")
            with self.assertRaises(inbox.InboxError):
                inbox.load_store(self.paths["store"])

    def test_config_values_are_validated_as_a_class(self):
        base = inbox.CONFIG.read_text(encoding="utf-8")
        cases = {
            "no lock path": re.sub(r"(?m)^lock = .*$\n", "", base),
            "nan timeout": base.replace("lock_timeout_seconds = 10.0", "lock_timeout_seconds = nan"),
            "negative timeout": base.replace("lock_timeout_seconds = 10.0", "lock_timeout_seconds = -1"),
            "string timeout": base.replace("lock_timeout_seconds = 10.0", 'lock_timeout_seconds = "5"'),
            "no timeout": base.replace("lock_timeout_seconds = 10.0\n", ""),
            "multiline title": base.replace('title = "Owner tasks"', 'title = """Owner\ntasks"""'),
            "comment title": base.replace('title = "Owner tasks"', 'title = "a <!-- b"'),
            "string priorities": re.sub(r"(?m)^priorities = .*$", 'priorities = "normal"', base),
            "spaced priority": re.sub(r"(?m)^priorities = .*$", 'priorities = ["normal", "very high"]', base),
        }
        for index, (name, text) in enumerate(cases.items()):
            path = self.folder / ("cfg%d.toml" % index)
            path.write_text(text, encoding="utf-8")
            overrides = dict(self.paths)
            if name == "no lock path":
                overrides["lock"] = None
            with self.assertRaises(inbox.InboxError, msg=name):
                inbox.load_config(path, overrides=overrides)

    def test_default_priority_must_be_one_of_the_priorities(self):
        base = inbox.CONFIG.read_text(encoding="utf-8")
        text = base.replace('default_priority = "normal"', 'default_priority = "nope"')
        path = self.folder / "cfg_default_priority.toml"
        path.write_text(text, encoding="utf-8")
        with self.assertRaises(inbox.InboxError):
            inbox.load_config(path, overrides=self.paths)

    def test_store_schema_and_bounds_are_validated(self):
        good = {"id": 1, "text": "a", "priority": "normal", "due": None, "state": "open"}
        cases = {
            "negative next_id": {"next_id": -2, "items": []},
            "zero next_id": {"next_id": 0, "items": []},
            "negative revision": {"revision": -1, "items": []},
            "bad rendered_rev": {"rendered_rev": "bad", "items": []},
            "empty item": {"items": [{}]},
            "non-dict item": {"items": ["x"]},
            "duplicate ids": {"items": [good, dict(good)]},
            "bad state": {"items": [dict(good, state="weird")]},
            "bad check": {"items": [dict(good, check={"path": 3})]},
            "non-int id": {"items": [dict(good, id="1")]},
            "missing due": {"items": [{k: v for k, v in good.items() if k != "due"}]},
            "null check": {"items": [dict(good, check=None)]},
            "empty check path": {"items": [dict(good, check={"path": " "})]},
            "non-string pattern": {"items": [dict(good, check={"path": "x", "pattern": 123})]},
            "null pattern": {"items": [dict(good, check={"path": "x", "pattern": None})]},
        }
        self.paths["store"].parent.mkdir(parents=True, exist_ok=True)
        for name, patch in cases.items():
            store = {"version": 1, "revision": 0, "next_id": 5, "items": []}
            store.update(patch)
            self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
            with self.assertRaises(inbox.InboxError, msg=name):
                inbox.load_store(self.paths["store"])
        store = {"version": 1, "revision": 0, "next_id": 5, "rendered_rev": 0, "items": [good]}
        self.paths["store"].write_text(json.dumps(store), encoding="utf-8")
        self.assertEqual(inbox.load_store(self.paths["store"])["items"], [good])

    def test_empty_check_path_is_refused(self):
        for value in ("", "   "):
            with self.assertRaises(inbox.InboxError):
                inbox.add(self.config, "wait for file", check_path=value)

    def test_reopen_at_current_revision_gets_a_new_fence(self):
        self.add("item")
        self.edit("- [ ] !normal item", "- [x] !normal item")
        inbox.sync(self.config)
        empty = self.markdown()
        self.write(empty + "\n- [ ] !normal item <!-- inbox:1 -->\n")
        inbox.sync(self.config)
        self.write(empty)
        inbox.sync(self.config)
        self.assertEqual(self.states(), {"item": "open"})

    def test_denied_path_is_not_resolved_on_disk(self):
        with mock.patch.object(inbox.os.path, "realpath", side_effect=AssertionError("probed")):
            self.assertTrue(inbox.denied(str(self.folder / "auth.json"), self.config))


if __name__ == "__main__":
    unittest.main()
