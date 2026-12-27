"""Shared fixture of the `bootstrap.ps1` tests."""
from __future__ import annotations

import hashlib
import os
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "tools" / "bootstrap.ps1"
DEFAULTS = ROOT / "defaults" / "installer.toml"
SHELL = shutil.which("pwsh") or shutil.which("powershell")
VERSION = "0.1.0-dev.1"
LAUNCHER_SHA = hashlib.sha256(b"launcher").hexdigest()


def snapshot(base: Path) -> dict[str, bytes | None]:
    return {
        str(p.relative_to(base)): (p.read_bytes() if p.is_file() else None)
        for p in sorted(base.rglob("*"))
    }


@unittest.skipUnless(os.name == "nt" and SHELL, "needs Windows and PowerShell")
class BootstrapCase(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.source = self.base / "source"
        (self.source / "prerelease").mkdir(parents=True)
        self.key = self.base / "keys" / "update-signing.pub"
        self.key.parent.mkdir()
        self.key.write_bytes(b"a-public-key-line\n")
        self.work = self.base / "work"
        self.work.mkdir()
        self.target = self.work / "prepared"
        self.make_assets({"ads-launcher.exe": b"launcher", "bin/daemon.exe": b"daemon"})

    def make_assets(self, files: dict[str, bytes], zinfo=None) -> None:
        folder = self.source / "prerelease"
        with zipfile.ZipFile(folder / f"ads-{VERSION}.zip", "w") as archive:
            for name, data in files.items():
                archive.writestr(name, data)
            for info, data in zinfo or []:
                archive.writestr(info, data)
        (folder / f"ads-{VERSION}.update.json").write_text("{}")
        (folder / f"ads-{VERSION}.update.json.sig").write_text("c2ln")

    def patch_zip(self, change) -> None:
        path = self.source / "prerelease" / f"ads-{VERSION}.zip"
        path.write_bytes(change(path.read_bytes()))

    def run_script(self, *, target=None, mode="download", source=None, config=None, key=None,
                   launcher=LAUNCHER_SHA):
        args = [
            SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT),
            "-Version", VERSION,
            "-Target", str(self.target if target is None else target),
            "-PublicKey", str(self.key if key is None else key),
            "-Source", str(self.source if source is None else source),
        ]
        if mode:
            args += ["-Mode", mode]
        if config:
            args += ["-Config", str(config)]
        if launcher:
            args += ["-LauncherSha256", launcher]
        return subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)

    def assert_refused(self, result, reason: str) -> None:
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("bootstrap blocked", result.stdout + result.stderr)
        self.assertIn(reason, result.stdout + result.stderr)

    def config_with(self, **overrides) -> Path:
        text = DEFAULTS.read_text(encoding="utf-8")
        for key, value in overrides.items():
            text, count = re.subn(rf"(?m)^{key} = .*$", lambda _m, k=key, v=value: f"{k} = {v}", text)
            self.assertEqual(count, 1, key)
        path = self.base / "config.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def powershell(self, snippet: str, *functions: str, cwd=None):
        script = SCRIPT.read_text(encoding="utf-8")
        defs = []
        if functions == ("*",):
            functions = tuple(n for n in re.findall(r"(?m)^function ([A-Za-z0-9-]+) \{", script) if n != "Stop-Bootstrap")
        for name in ("Stop-Bootstrap", *functions):
            match = re.search(rf"(?ms)^function {re.escape(name)} {{.*?^}}", script)
            self.assertIsNotNone(match, name)
            defs.append(match.group(0))
        path = self.base / "probe.ps1"
        path.write_text("$ErrorActionPreference = 'Stop'\n" + "\n".join(defs) + "\n" + snippet, encoding="utf-8")
        return subprocess.run([SHELL, "-NoProfile", "-NonInteractive", "-File", str(path)],
                              capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120, cwd=cwd)
