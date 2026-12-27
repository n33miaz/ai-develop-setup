"""Tests of `bootstrap.ps1`: how the script reads installer.toml."""
from __future__ import annotations

import re
import subprocess
import unittest

from bootstrap_testkit import DEFAULTS, SCRIPT, SHELL, VERSION, BootstrapCase


class BootstrapTests(BootstrapCase):
    def test_check_mode_is_the_default_in_the_config(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", VERSION, "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Source", str(self.source)]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.target.exists())

    def test_reads_the_documented_toml_value_forms(self) -> None:
        config = self.config_with(bootstrap_mode="'check'", bootstrap_max_entries="5_000 # explained")
        result = self.run_script(mode=None, config=config)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("nothing was written", result.stdout)

    def test_reads_escaped_backslashes_in_basic_strings(self) -> None:
        escaped = str(self.source).replace("\\", "\\\\")
        config = self.config_with(bootstrap_source=f'"{escaped}"', bootstrap_mode='"check"')
        args = [SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT), "-Version", VERSION,
                "-Target", str(self.target), "-PublicKey", str(self.key), "-Config", str(config)]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8",
                                errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("nothing was written", result.stdout)

    def test_reads_unicode_escapes_in_basic_strings(self) -> None:
        escaped = str(self.source.parent).replace("\\", "\\\\") + "\\\\\\u0073ourc\\U00000065"
        config = self.config_with(bootstrap_source=f'"{escaped}"')
        args = [SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT), "-Version", VERSION,
                "-Target", str(self.target), "-PublicKey", str(self.key), "-Config", str(config)]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8",
                                errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("nothing was written", result.stdout)

    def test_refuses_invalid_escapes_in_basic_strings(self) -> None:
        for value in (r"C:\Temp", r"C:\New", r"\u12", r"\uD800", r"\U00110000", r"\UFFFFFFFF"):
            with self.subTest(value=value):
                config = self.config_with(bootstrap_source=f'"{value}"')
                self.assert_refused(self.run_script(mode="check", config=config), "unsupported escape")

    def test_reads_hex_octal_binary_integers_and_quoted_keys(self) -> None:
        for value in ("0x20", "0o40", "0b100000", "0x2_0"):
            with self.subTest(value=value):
                config = self.config_with(bootstrap_max_entries=value)
                self.assertEqual(self.run_script(mode="check", config=config).returncode, 0, value)
        config = self.config_with(bootstrap_max_entries="0x1")
        self.assert_refused(self.run_script(config=config), "too many entries")
        text = DEFAULTS.read_text(encoding="utf-8")
        text = re.sub(r'(?m)^bootstrap_mode = .*$', "\"bootstrap_mode\" = 'download'", text)
        path = self.base / "quoted.toml"
        path.write_text(text, encoding="utf-8")
        self.assert_refused(self.run_script(mode=None, config=path, launcher=""), "launcher sha256 missing")


if __name__ == "__main__":
    unittest.main()
