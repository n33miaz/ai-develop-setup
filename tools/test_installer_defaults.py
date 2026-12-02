from __future__ import annotations

import pathlib
import subprocess
import unittest


class InstallerDefaultsTests(unittest.TestCase):
    def test_launcher_installer_defaults(self) -> None:
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "ads-launcher", "installer_defaults_tests"],
            cwd=pathlib.Path(__file__).resolve().parent.parent,
            check=True,
        )


if __name__ == "__main__":
    unittest.main()
