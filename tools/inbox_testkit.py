"""Helpers shared by the inbox tests: a case on a temporary folder."""

import json
import tempfile
import unittest
from pathlib import Path

import inbox

ROOT = Path(__file__).resolve().parent.parent


class InboxCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.paths = {
            "store": self.folder / "data" / "inbox.json",
            "markdown": self.folder / "tasks.md",
            "lock": self.folder / "data" / "inbox.lock",
        }
        self.config = inbox.load_config(overrides=self.paths)

    def add(self, text, **kwargs):
        return inbox.add(self.config, text, **kwargs)[0]

    def markdown(self):
        return self.paths["markdown"].read_text(encoding="utf-8")

    def write(self, text):
        self.paths["markdown"].write_text(text, encoding="utf-8")

    def edit(self, old, new):
        text = self.markdown()
        self.assertIn(old, text)
        self.write(text.replace(old, new))

    def delete_lines(self, *words):
        kept = [line for line in self.markdown().splitlines() if not any(w in line for w in words)]
        self.write("\n".join(kept) + "\n")

    def states(self):
        store = json.loads(self.paths["store"].read_text(encoding="utf-8"))
        return {i["text"]: i["state"] for i in store["items"]}
