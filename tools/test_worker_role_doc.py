"""ADR 0038 says how a leased task fits the queue code that assumes every running task is local."""

import re
import unittest

from check_deps import ROOT

ADR = ROOT / "docs" / "adr" / "0038-worker-role-for-a-second-machine.md"
# Each function reads `running` as "a session on this machine"; a leased task breaks that.
RUNNING_READERS = {
    "next_dispatchable_task": "crates/core/src/queue.rs",
    "recover_running": "crates/daemon/src/api/recovery.rs",
}


def section(title):
    text = ADR.read_text(encoding="utf-8")
    match = re.search(rf"^#+ {re.escape(title)}\n(.*?)(?=^#|\Z)", text, re.S | re.M)
    if match is None:
        raise AssertionError(f"section not found in ADR 0038: {title}")
    return match.group(1)


class WorkerRoleDocTest(unittest.TestCase):
    def test_running_limit_is_per_executor(self):
        rule = next(
            (line for line in section("3. Autorização").splitlines() if "**Limite por executor.**" in line),
            "",
        )
        self.assertIn("`running`", rule)
        self.assertIn("conta só as tarefas locais", rule)

    def test_follow_ups_cover_every_reader_of_running(self):
        follow_ups = section("Consequências")
        for name, path in RUNNING_READERS.items():
            with self.subTest(name=name):
                self.assertIn(f"fn {name}(", (ROOT / path).read_text(encoding="utf-8"))
                self.assertIn(f"`{name}`", follow_ups)
        self.assertIn("`queue.get`", follow_ups)
        self.assertIn("`running_session_id`", follow_ups)


if __name__ == "__main__":
    unittest.main()
