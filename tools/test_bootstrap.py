from __future__ import annotations

import hashlib
import os
import re
import shutil
import struct
import subprocess
import sys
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
class BootstrapTests(unittest.TestCase):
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

    def test_downloads_extracts_and_prints_the_key_hash(self) -> None:
        before = snapshot(self.base)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        digest = hashlib.sha256(self.key.read_bytes()).hexdigest()
        self.assertIn(f"public key sha256: {digest}", result.stdout)
        names = sorted(p.name for p in self.target.iterdir())
        self.assertEqual(names, [f"ads-{VERSION}", f"ads-{VERSION}.update.json",
                                 f"ads-{VERSION}.update.json.sig", f"ads-{VERSION}.zip"])
        self.assertEqual((self.target / f"ads-{VERSION}" / "bin" / "daemon.exe").read_bytes(), b"daemon")
        after = snapshot(self.base)
        added = {k for k in after if k not in before}
        self.assertTrue(all(k.startswith(str(self.target.relative_to(self.base))) for k in added), added)
        self.assertEqual({k: v for k, v in before.items()}, {k: after[k] for k in before})

    def test_check_mode_writes_nothing(self) -> None:
        before = snapshot(self.base)
        result = self.run_script(mode="check")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("nothing was written", result.stdout)
        self.assertEqual(snapshot(self.base), before)
        self.assertFalse(self.target.exists())

    def test_check_mode_is_the_default_in_the_config(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", VERSION, "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Source", str(self.source)]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(self.target.exists())

    def test_check_mode_reports_a_missing_asset(self) -> None:
        (self.source / "prerelease" / f"ads-{VERSION}.update.json.sig").unlink()
        self.assert_refused(self.run_script(mode="check"), "asset not found")

    def test_refuses_a_non_empty_target(self) -> None:
        self.target.mkdir()
        (self.target / "keep.txt").write_text("mine")
        before = snapshot(self.base)
        self.assert_refused(self.run_script(), "not empty")
        self.assertEqual(snapshot(self.base), before)

    def test_accepts_an_existing_empty_target(self) -> None:
        self.target.mkdir()
        self.assertEqual(self.run_script().returncode, 0)

    def test_refuses_unsafe_target_paths(self) -> None:
        before = snapshot(self.base)
        for target in (
            "relative\\folder",
            str(self.work) + "\\..\\escape",
            "C:\\",
            "\\\\server\\share\\folder",
            str(self.work / "missing-parent" / "child"),
            str(self.work) + "\\bad|name",
        ):
            with self.subTest(target=target):
                result = self.run_script(target=target)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("bootstrap blocked", result.stdout + result.stderr)
        self.assertEqual(snapshot(self.base), before)

    def test_refuses_a_target_behind_a_junction(self) -> None:
        real = self.base / "real"
        real.mkdir()
        link = self.work / "link"
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(real)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        self.assert_refused(self.run_script(target=link / "inner"), "link")
        self.assert_refused(self.run_script(target=link), "link")
        self.assertEqual(list(real.iterdir()), [])

    def test_refuses_a_linked_source_asset(self) -> None:
        asset = self.source / "prerelease" / f"ads-{VERSION}.update.json"
        asset.unlink()
        outside = self.base / "outside.json"
        outside.write_text("{}")
        made = subprocess.run(["cmd", "/c", "mklink", str(asset), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a symbolic link here")
        self.assert_refused(self.run_script(mode="check"), "link")

    def test_refuses_unsafe_archive_entries(self) -> None:
        link = zipfile.ZipInfo("shortcut")
        link.external_attr = 0o120777 << 16
        reparse = zipfile.ZipInfo("reparse")
        reparse.external_attr = 0x400
        cases = {
            "backslash traversal": ({"ads-launcher.exe": b"launcher", "..#evil.txt": b"x"}, "unsafe entry name: ..\\evil.txt"),
            "parent segment": ({"a/../../evil.txt": b"x"}, "unsafe entry name"),
            "absolute": ({"/abs.txt": b"x"}, "unsafe entry name"),
            "drive": ({"C:/abs.txt": b"x"}, "unsafe entry name"),
            "reserved": ({"nul.txt": b"x"}, "reserved name"),
            "symlink": ({}, "link or special"),
            "reparse": ({}, "reparse point"),
        }
        for label, (files, reason) in cases.items():
            with self.subTest(label):
                extra = [(link, b"target")] if label == "symlink" else [(reparse, b"x")] if label == "reparse" else None
                self.make_assets(files, extra)
                if label == "backslash traversal":
                    self.patch_zip(lambda raw: raw.replace(b"..#evil.txt", b"..\\evil.txt"))
                target = self.work / f"t-{label.replace(' ', '-')}"
                result = self.run_script(target=target)
                self.assertNotEqual(result.returncode, 0, result.stdout)
                self.assertIn("bootstrap blocked", result.stdout + result.stderr)
                if reason:
                    self.assertIn(reason, result.stdout + result.stderr)
                self.assertFalse((target / f"ads-{VERSION}").exists())
                self.assertFalse((self.work / "evil.txt").exists())
                self.assertFalse((self.base / "evil.txt").exists())

    def test_refuses_duplicate_entries(self) -> None:
        self.make_assets({"a.txt": b"1"}, [(zipfile.ZipInfo("A.TXT"), b"2")])
        self.assert_refused(self.run_script(), "duplicate entry")

    def test_refuses_an_archive_over_the_limits(self) -> None:
        config = self.config_with(bootstrap_max_entries=1)
        self.assert_refused(self.run_script(config=config), "too many entries")
        config = self.config_with(bootstrap_max_extracted_bytes=4)
        self.assert_refused(self.run_script(target=self.work / "second", config=config), "extraction limit")
        config = self.config_with(bootstrap_max_asset_bytes=4)
        self.assert_refused(self.run_script(target=self.work / "third", config=config), "unexpected size")

    def test_refuses_an_archive_directory_over_the_limit_before_opening_it(self) -> None:
        config = self.config_with(bootstrap_max_entries=2)

        def claim_entries(raw: bytes) -> bytes:
            end = raw.rfind(b"PK\x05\x06")
            return raw[:end + 10] + struct.pack("<H", 500) + raw[end + 12:]

        self.patch_zip(claim_entries)
        self.assert_refused(self.run_script(config=config), "too many entries")
        self.assertFalse((self.target / f"ads-{VERSION}").exists())

        self.make_assets({"ads-launcher.exe": b"launcher", "bin/daemon.exe": b"daemon"})

        def claim_size(raw: bytes) -> bytes:
            end = raw.rfind(b"PK\x05\x06")
            return raw[:end + 12] + struct.pack("<I", 50_000_000) + raw[end + 16:]

        self.patch_zip(claim_size)
        self.assert_refused(self.run_script(target=self.work / "second", config=config), "too many entries")

    def test_unc_key_paths_are_not_resolved(self) -> None:
        snippet = (
            "$script:touched = $false\n"
            "function Resolve-Path { $script:touched = $true; $null }\n"
            "foreach ($p in '\\\\\\\\host\\\\share\\\\key.pub', '//host/share/key.pub') {\n"
            "  if (Resolve-LocalPath $p) { throw 'resolved' }\n"
            "}\n"
            "if ($script:touched) { throw 'Resolve-Path was called' }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_workflow_triggers_cover_the_bootstrap_files(self) -> None:
        text = (ROOT / ".github" / "workflows" / "clean-pc.yml").read_text(encoding="utf-8")
        for path in ("tools/bootstrap.ps1", "tools/test_bootstrap.py", "docs/installer.md"):
            self.assertIn(f'- "{path}"', text)

    def test_doc_marks_the_launcher_hash_optional_for_check(self) -> None:
        text = (ROOT / "docs" / "installer.md").read_text(encoding="utf-8")
        self.assertIn("[-LauncherSha256 <hash>]", text)

    def test_refuses_insecure_or_missing_inputs(self) -> None:
        self.assert_refused(self.run_script(source="http://example.invalid/releases"), "https or a local folder")
        self.assert_refused(self.run_script(source=self.base / "nowhere"), "source folder not found")
        self.assert_refused(self.run_script(key=self.base / "no-key.pub"), "public key file not found")
        self.assertFalse(self.target.exists())

    def test_refuses_a_bad_version(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", "..\\x", "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Source", str(self.source), "-Mode", "check"]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assert_refused(result, "unsafe characters")

    def test_no_source_configured_refuses(self) -> None:
        args = [SHELL, "-NoProfile", "-File", str(SCRIPT), "-Version", VERSION, "-Target", str(self.target),
                "-PublicKey", str(self.key), "-Mode", "check"]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assert_refused(result, "no source configured")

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

    def test_download_requires_the_trusted_launcher_hash(self) -> None:
        before = snapshot(self.base)
        self.assert_refused(self.run_script(launcher=""), "launcher sha256 missing")
        self.assert_refused(self.run_script(launcher="nothex"), "64 hex")
        self.assertEqual(snapshot(self.base), before)

    def test_refuses_a_launcher_that_differs_from_the_trusted_hash(self) -> None:
        result = self.run_script(launcher="0" * 64)
        self.assert_refused(result, "does not match the trusted sha256")
        self.assertNotIn("prepared", result.stdout)
        self.assertFalse((self.target / f"ads-{VERSION}").exists())

    def test_refuses_a_package_without_a_launcher(self) -> None:
        self.make_assets({"bin/daemon.exe": b"daemon"})
        result = self.run_script()
        self.assert_refused(result, "no ads-launcher.exe")
        self.assertNotIn("prepared", result.stdout)

    def test_an_oversized_asset_is_not_fully_written(self) -> None:
        config = self.config_with(bootstrap_max_asset_bytes=4)
        self.assert_refused(self.run_script(config=config), "unexpected size")
        written = [p.stat().st_size for p in self.target.iterdir()]
        self.assertTrue(written and all(size <= 4 for size in written), written)

    def test_an_existing_file_is_never_overwritten(self) -> None:
        sentinel = self.base / "sentinel.json"
        sentinel.write_text("mine")
        result = self.powershell(
            f"$bytes = [byte[]](1,2,3); $s = New-Object IO.MemoryStream(,$bytes); "
            f"Copy-Limited $s '{sentinel}' 100 'x' '{self.base}'",
            "Copy-Limited", "Open-NewFile", "Remove-WrittenFile", "Assert-HandleInside", "Get-HandlePath", "Initialize-HandleApi",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already exists", result.stdout + result.stderr)
        self.assertEqual(sentinel.read_text(), "mine")

    def test_a_redirect_to_http_is_refused(self) -> None:
        result = self.powershell(
            "try { Resolve-Redirect ([Uri] 'https://a.example/x') 'http://b.example/y' | Out-Null; 'allowed' } "
            "catch { $_.Exception.Message }",
            "Resolve-Redirect",
        )
        self.assertIn("redirect leaves https", result.stdout)
        ok = self.powershell("(Resolve-Redirect ([Uri] 'https://a.example/x/y') '../z').AbsoluteUri", "Resolve-Redirect")
        self.assertEqual(ok.stdout.strip(), "https://a.example/z")

    def test_download_refuses_a_linked_asset(self) -> None:
        asset = self.source / "prerelease" / f"ads-{VERSION}.update.json"
        asset.unlink()
        outside = self.base / "outside.json"
        outside.write_text("{}")
        made = subprocess.run(["cmd", "/c", "mklink", str(asset), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a symbolic link here")
        self.assert_refused(self.run_script(), "link")
        self.assertFalse((self.target / f"ads-{VERSION}.update.json").exists())

    def test_refuses_a_channel_folder_behind_a_junction(self) -> None:
        real = self.base / "real-channel"
        (self.source / "prerelease").rename(real)
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(self.source / "prerelease"), str(real)],
                              capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        self.assert_refused(self.run_script(mode="check"), "link")
        self.assert_refused(self.run_script(), "link")
        self.assertFalse(self.target.exists())

    def test_refuses_unc_sources_before_touching_them(self) -> None:
        bs = chr(92)
        for source in (bs * 2 + "localhost" + bs + "share", "//localhost/share/releases", bs * 2 + "?" + bs + "UNC" + bs + "localhost"):
            for mode in ("check", "download"):
                with self.subTest(source=source, mode=mode):
                    self.assert_refused(self.run_script(source=source, mode=mode), "https or a local folder")
        self.assertFalse(self.target.exists())

    def test_a_locked_folder_cannot_be_opened_for_writing(self) -> None:
        folder = self.base / "locked"
        folder.mkdir()
        script = (
            "$src = Get-Content -Raw -LiteralPath $env:ADS_SCRIPT;"
            "$m = [regex]::Match($src, \"(?s)Add-Type -TypeDefinition @'\\r?\\n(.*?)\\r?\\n'@\");"
            "Add-Type -TypeDefinition $m.Groups[1].Value;"
            "Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; "
            "using Microsoft.Win32.SafeHandles; public static class Probe { "
            "[DllImport(\"kernel32.dll\", CharSet = CharSet.Unicode, SetLastError = true)] "
            "static extern SafeFileHandle CreateFileW(string n, uint a, uint s, IntPtr x, uint d, uint f, IntPtr t); "
            "public static int Try(string p) { var h = CreateFileW(p, 0x40000000, 7, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero); "
            "return h.IsInvalid ? Marshal.GetLastWin32Error() : 0; } }';"
            "$h = [AdsBootstrapNative]::OpenDirectory($env:ADS_FOLDER);"
            "[Probe]::Try($env:ADS_FOLDER)"
        )
        env = dict(os.environ, ADS_SCRIPT=str(SCRIPT), ADS_FOLDER=str(folder))
        result = subprocess.run([SHELL, "-NoProfile", "-NonInteractive", "-Command", script], env=env,
                                capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assertEqual(result.stdout.strip(), "32", result.stdout + result.stderr)

    @unittest.skipUnless(shutil.which("powershell"), "needs Windows PowerShell")
    def test_a_short_name_parent_in_the_target_is_accepted(self) -> None:
        import ctypes
        parent = self.base / "a_very_long_directory_name_for_short_path"
        parent.mkdir()
        buffer = ctypes.create_unicode_buffer(520)
        ctypes.windll.kernel32.GetShortPathNameW(str(parent), buffer, 520)
        if "~" not in buffer.value:
            self.skipTest("8.3 names are disabled on this volume")
        target = Path(buffer.value) / "prepared"
        args = [shutil.which("powershell"), "-NoProfile", "-NonInteractive", "-File", str(SCRIPT),
                "-Version", VERSION, "-Target", str(target), "-PublicKey", str(self.key),
                "-Source", str(self.source), "-Mode", "download", "-LauncherSha256", LAUNCHER_SHA]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((parent / "prepared" / f"ads-{VERSION}" / "ads-launcher.exe").is_file())

    def test_relative_paths_resolve_in_the_powershell_location(self) -> None:
        decoy_dir = self.base / "elsewhere"
        (decoy_dir / "keys").mkdir(parents=True)
        (decoy_dir / "keys" / "update-signing.pub").write_bytes(b"decoy")
        command = (f"Set-Location '{self.base}'; & '{SCRIPT}' -Version {VERSION} -Target '{self.target}' "
                   f"-PublicKey 'keys/update-signing.pub' -Source 'source' -Mode check")
        result = subprocess.run([SHELL, "-NoProfile", "-NonInteractive", "-Command", command],
                                capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120, cwd=decoy_dir)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        digest = hashlib.sha256(self.key.read_bytes()).hexdigest()
        self.assertIn(f"public key sha256: {digest}", result.stdout)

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

    def test_refuses_reserved_names_the_launcher_refuses(self) -> None:
        for name in ("NUL .txt", "COM" + chr(0xb9) + ".log", "con", "a/Lpt3.txt"):
            with self.subTest(name=name):
                self.make_assets({"ads-launcher.exe": b"launcher", name: b"x"})
                result = self.run_script(target=self.work / f"r{abs(hash(name))}")
                self.assertNotEqual(result.returncode, 0, name)
                self.assertIn("reserved name", result.stdout + result.stderr)

    def test_mixed_separator_unc_paths_never_reach_the_resolver(self) -> None:
        bs = chr(92)
        paths = [bs + "/host/share/key.pub", "/" + bs + "host/share/key.pub"]
        literal = ", ".join("'" + p + "'" for p in paths)
        snippet = (
            "$script:touched = 0\n"
            "function Resolve-Path { $script:touched++; $null }\n"
            f"foreach ($p in {literal}) {{ if (Resolve-LocalPath $p) {{ throw 'resolved' }} }}\n"
            "if ($script:touched -ne 0) { throw \"Resolve-Path was called $($script:touched) times\" }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_download_does_not_probe_remote_assets_with_head(self) -> None:
        snippet = (
            "$script:methods = @()\n"
            "function Open-Remote { param($Uri, $Method) $script:methods += $Method; throw 'server answered 405' }\n"
            "$assets = @(1..3 | ForEach-Object { [pscustomobject]@{ Name = \"a$_\"; From = \"https://h/x$_\"; To = 'C:/x'; Remote = $true } })\n"
            "Confirm-DownloadAssets $assets\n"
            "if ($script:methods -contains 'HEAD') { throw 'HEAD was sent' }\n"
        )
        result = self.powershell(snippet, "Confirm-DownloadAssets", "Test-Asset")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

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

    def test_uses_the_configured_signature_suffix(self) -> None:
        folder = self.source / "prerelease"
        sig = folder / f"ads-{VERSION}.update.json.sig"
        config = self.config_with(manifest_signature_suffix='".asc"')
        self.assert_refused(self.run_script(mode="check", config=config), "update.json.asc")
        sig.rename(folder / f"ads-{VERSION}.update.json.asc")
        self.assertEqual(self.run_script(mode="check", config=config).returncode, 0)
        self.assertEqual(self.run_script(config=config).returncode, 0)
        self.assertTrue((self.target / f"ads-{VERSION}.update.json.asc").is_file())
        for bad in ('"sig"', '"."', '"./x"', '"..\\\\x"'):
            with self.subTest(suffix=bad):
                config = self.config_with(manifest_signature_suffix=bad)
                self.assert_refused(self.run_script(mode="check", config=config), "manifest_signature_suffix")

    def test_a_version_the_packager_accepts_can_be_downloaded(self) -> None:
        sys.path.insert(0, str(ROOT / "tools" / "package"))
        try:
            import build_package
        finally:
            sys.path.pop(0)
        longest = "1.2.3+" + "a" * 58
        too_long = longest + "a"
        build_package.check_version(longest)
        with self.assertRaises(build_package.PackageError):
            build_package.check_version(too_long)
        folder = self.source / "prerelease"
        for suffix in (".zip", ".update.json", ".update.json.sig"):
            shutil.copy(folder / f"ads-{VERSION}{suffix}", folder / f"ads-{longest}{suffix}")
        args = [SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT), "-Version", longest,
                "-Target", str(self.target), "-PublicKey", str(self.key), "-Source", str(self.source),
                "-Mode", "check"]
        result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def zip_with_entries(self, count: int, declared: int | None = None) -> Path:
        path = self.base / "many.zip"
        with zipfile.ZipFile(path, "w") as archive:
            for i in range(count):
                archive.writestr(f"f{i}", b"")
        if declared is not None:
            raw = path.read_bytes()
            end = raw.rfind(b"PK\x05\x06")
            raw = raw[:end + 8] + struct.pack("<HH", declared, declared) + raw[end + 12:]
            path.write_bytes(raw)
        return path

    def test_accepts_a_zip64_directory_within_the_configured_limit(self) -> None:
        path = self.zip_with_entries(70000)
        ok = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 100000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
        over = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 60000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(over.returncode, 0)
        self.assertIn("too many entries", over.stdout + over.stderr)

    def test_counts_the_records_not_the_declared_total(self) -> None:
        path = self.zip_with_entries(10, declared=1)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_a_write_that_lands_outside_the_folder_is_refused_and_removed(self) -> None:
        inside = self.base / "inside"
        outside = self.base / "outside"
        inside.mkdir()
        outside.mkdir()
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(inside / "swap"), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        snippet = (
            f"$bytes = [byte[]](1,2,3); $s = New-Object IO.MemoryStream(,$bytes); "
            f"Copy-Limited $s '{inside / 'swap' / 'x.bin'}' 100 'x' '{inside}'"
        )
        result = self.powershell(snippet, "Copy-Limited", "Open-NewFile", "Remove-WrittenFile",
                                 "Assert-HandleInside", "Get-HandlePath", "Initialize-HandleApi")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("leaves the target folder", result.stdout + result.stderr)
        self.assertEqual(list(outside.iterdir()), [])

    def test_a_zip64_marker_in_a_disk_field_is_read_from_the_zip64_record(self) -> None:
        path = self.zip_with_entries(70000)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        # Small 32-bit totals, but a disk field the reader treats as the ZIP64 marker.
        raw = raw[:end + 4] + struct.pack("<HHHHII", 0xFFFF, 0xFFFF, 1, 1, 0, 0) + raw[end + 20:]
        path.write_bytes(raw)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_a_decoy_zip64_record_does_not_hide_the_real_directory(self) -> None:
        path = self.zip_with_entries(20)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        real_start = struct.unpack_from("<I", raw, end + 16)[0]
        # A ZIP64 record that points at a tiny fake directory, while the 32-bit fields keep the real one.
        record = struct.pack("<IQHHIIQQQQ", 0x06064B50, 44, 45, 45, 0, 0, 1, 1, 10, 0)
        locator = struct.pack("<IIQI", 0x07064B50, 0, end, 1)
        eocd = raw[end:end + 4] + struct.pack("<HHHHII", 0, 0, 1, 1, 0xFFFFFFFF, real_start) + raw[end + 20:]
        path.write_bytes(raw[:end] + record + locator + eocd)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 5", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("too many entries", result.stdout + result.stderr)

    def test_a_target_on_a_network_drive_is_refused(self) -> None:
        folder = self.base / "mapped"
        folder.mkdir()
        functions = ("Resolve-TargetFolder", "Get-CanonicalFolder", "Assert-NoLinkInPath", "Test-ReparsePoint",
                     "Get-HandlePath", "Initialize-HandleApi", "Get-DriveKind", "Test-LocalDrive")
        by_letter = self.powershell(
            "function Get-DriveKind { 'Network' }\n"
            f"Resolve-TargetFolder '{folder / 'prepared'}'", *functions)
        self.assertNotEqual(by_letter.returncode, 0)
        self.assertIn("not a plain local path", by_letter.stdout + by_letter.stderr)
        by_handle = self.powershell(
            "function Get-HandlePath { '\\\\host\\share\\mapped' }\n"
            f"Resolve-TargetFolder '{folder / 'prepared'}'", *functions)
        self.assertNotEqual(by_handle.returncode, 0)
        self.assertIn("not a plain local path", by_handle.stdout + by_handle.stderr)
        local = self.powershell(f"Resolve-TargetFolder '{folder / 'prepared'}'", *functions)
        self.assertEqual(local.returncode, 0, local.stdout + local.stderr)

    def test_a_path_on_a_network_drive_is_not_resolved(self) -> None:
        snippet = (
            "$script:touched = $false\n"
            "function Get-DriveKind { param($Path) if ($Path -like 'Z:*') { 'Network' } else { 'Fixed' } }\n"
            "function Get-Location { [pscustomobject]@{ ProviderPath = 'Z:\\work' } }\n"
            "function Resolve-Path { param($LiteralPath) $script:touched = $true\n"
            "  [pscustomobject]@{ ProviderPath = 'Z:\\work\\installer.toml'; Provider = [pscustomobject]@{ Name = 'FileSystem' } } }\n"
            "foreach ($p in 'Z:\\installer.toml', 'installer.toml', '.\\installer.toml') {\n"
            "  if (Resolve-LocalPath $p) { throw \"resolved $p\" }\n"
            "}\n"
            "if ($script:touched) { throw 'Resolve-Path was called' }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_named_drive_or_home_path_is_not_resolved(self) -> None:
        snippet = (
            "$script:touched = @()\n"
            "function Get-DriveKind { param($Path) 'Fixed' }\n"
            "function Get-Location { [pscustomobject]@{ ProviderPath = 'C:\\work' } }\n"
            "function Resolve-Path { param($LiteralPath) $script:touched += $LiteralPath\n"
            "  [pscustomobject]@{ ProviderPath = 'C:\\work\\installer.toml'; Provider = [pscustomobject]@{ Name = 'FileSystem' } } }\n"
            "foreach ($p in 'NetShare:\\installer.toml', 'ab:installer.toml', '~', '~\\installer.toml', '~/installer.toml',\n"
            "            'cfg\\installer.toml:stream', 'C:\\work\\installer.toml:stream') {\n"
            "  if (Resolve-LocalPath $p) { throw \"resolved $p\" }\n"
            "}\n"
            "if ($script:touched.Count) { throw \"Resolve-Path was called for $($script:touched -join ', ')\" }\n"
            "if (-not (Resolve-LocalPath 'installer.toml')) { throw 'a plain relative path was refused' }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_single_letter_psdrive_is_not_touched(self) -> None:
        snippet = (
            "$free = [char[]] 'QRSTUVWXYPONMLKJIH' | Where-Object { -not (Get-PSDrive -Name $_ -ErrorAction SilentlyContinue) }\n"
            "$fs, $reg = [string] $free[0], [string] $free[1]\n"
            f"New-PSDrive -Name $fs -PSProvider FileSystem -Root '{self.base}' | Out-Null\n"
            "New-PSDrive -Name $reg -PSProvider Registry -Root 'HKCU:\\' | Out-Null\n"
            "$script:touched = @()\n"
            "function Resolve-Path { param($LiteralPath) $script:touched += $LiteralPath }\n"
            "function Test-Path { param($LiteralPath, $PathType) $script:touched += $LiteralPath; $true }\n"
            "foreach ($p in \"${fs}:\\keys\\update-signing.pub\", \"${reg}:\\Software\") {\n"
            "  if (Resolve-LocalPath $p) { throw \"resolved $p\" }\n"
            "}\n"
            "$refused = $false\n"
            "try { Resolve-TargetFolder \"${fs}:\\prepared\" } catch { $refused = \"$_\" -like '*not a plain local path*' }\n"
            "if (-not $refused) { throw 'a PSDrive target was not refused as non-local' }\n"
            "if ($script:touched.Count) { throw \"touched $($script:touched -join ', ')\" }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Resolve-TargetFolder", "Get-DriveKind", "Test-LocalDrive",
                                 "Get-CanonicalFolder", "Assert-NoLinkInPath", "Test-ReparsePoint")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_target_with_a_stream_colon_is_refused(self) -> None:
        before = snapshot(self.base)
        target = str(self.work) + "\\t1:stream"
        for mode in ("check", "download"):
            with self.subTest(mode=mode):
                self.assert_refused(self.run_script(target=target, mode=mode), "not a plain local path")
        self.assertEqual(snapshot(self.base), before)

    def test_lock_folder_refuses_a_file(self) -> None:
        file = self.base / "plain.txt"
        file.write_text("x")
        result = self.powershell(f"Lock-Folder '{file}'", "Lock-Folder", "Initialize-HandleApi", "Get-HandlePath",
                                 "Assert-NoLinkInPath", "Test-ReparsePoint")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("is not a folder", result.stdout + result.stderr)

    def test_a_target_filled_or_replaced_after_the_check_is_refused(self) -> None:
        functions = ("Open-TargetFolder", "Lock-Folder", "Initialize-HandleApi", "Get-HandlePath",
                     "Assert-NoLinkInPath", "Test-ReparsePoint")
        filled = self.work / "filled"
        filled.mkdir()
        (filled / "late.txt").write_text("x")
        result = self.powershell(f"Open-TargetFolder '{filled}'", *functions)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("target folder is not empty", result.stdout + result.stderr)
        replaced = self.work / "replaced"
        replaced.write_text("x")
        result = self.powershell(f"Open-TargetFolder '{replaced}'", *functions)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("is not a folder", result.stdout + result.stderr)
        fresh = self.work / "fresh"
        result = self.powershell(f"$h = Open-TargetFolder '{fresh}'; $h.Dispose(); 'ok'", *functions)
        self.assertEqual(result.stdout.strip(), "ok", result.stdout + result.stderr)
        self.assertTrue(fresh.is_dir())

    def test_an_oversized_zip64_locator_offset_is_a_clean_refusal(self) -> None:
        path = self.zip_with_entries(70000)
        raw = path.read_bytes()
        end = raw.rfind(b"PK\x05\x06")
        locator = end - 20
        self.assertEqual(raw[locator:locator + 4], b"PK\x06\x07")
        raw = raw[:locator + 8] + b"\xff" * 8 + raw[locator + 16:]
        path.write_bytes(raw)
        result = self.powershell(f"Assert-ZipDirectoryWithinLimit '{path}' 100000", "Assert-ZipDirectoryWithinLimit", "Read-ExactBytes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("archive directory not found", result.stdout + result.stderr)

    def test_a_config_behind_a_junction_or_on_unc_is_refused(self) -> None:
        real = self.base / "cfg"
        real.mkdir()
        (real / "installer.toml").write_text(DEFAULTS.read_text(encoding="utf-8"), encoding="utf-8")
        link = self.base / "cfg_link"
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(real)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        self.assert_refused(self.run_script(mode="check", config=link / "installer.toml"), "path goes through a link")
        self.assert_refused(self.run_script(mode="check", config="\\\\host\\share\\installer.toml"), "config file not found")

    def test_a_refused_write_is_removed_through_its_handle_not_its_path(self) -> None:
        inside = self.base / "inside2"
        outside = self.base / "outside2"
        inside.mkdir()
        outside.mkdir()
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(inside / "swap"), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        snippet = (
            "function Remove-Item { throw 'removed by path' }\n"
            f"$bytes = [byte[]](1,2,3); $s = New-Object IO.MemoryStream(,$bytes); "
            f"Copy-Limited $s '{inside / 'swap' / 'x.bin'}' 100 'x' '{inside}'"
        )
        result = self.powershell(snippet, "Copy-Limited", "Open-NewFile", "Remove-WrittenFile",
                                 "Assert-HandleInside", "Get-HandlePath", "Initialize-HandleApi")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("leaves the target folder", result.stdout + result.stderr)
        self.assertNotIn("removed by path", result.stdout + result.stderr)
        self.assertEqual(list(outside.iterdir()), [])

    def test_a_relative_path_from_a_unc_location_is_not_resolved(self) -> None:
        snippet = (
            "$script:touched = $false\n"
            "function Get-Location { [pscustomobject]@{ ProviderPath = '\\\\host\\share\\dir' } }\n"
            "function Resolve-Path { $script:touched = $true\n"
            "  [pscustomobject]@{ ProviderPath = '\\\\host\\share\\dir\\installer.toml'; Provider = [pscustomobject]@{ Name = 'FileSystem' } } }\n"
            "foreach ($p in 'installer.toml', '.\\installer.toml', '\\installer.toml', 'sub/installer.toml') {\n"
            "  if (Resolve-LocalPath $p) { throw \"resolved $p\" }\n"
            "}\n"
            "if ($script:touched) { throw 'Resolve-Path was called' }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_path_that_resolves_to_unc_is_not_returned(self) -> None:
        snippet = (
            "function Get-Location { [pscustomobject]@{ ProviderPath = 'C:\\work' } }\n"
            "$script:answer = '\\\\host\\share\\installer.toml'\n"
            "function Resolve-Path { [pscustomobject]@{ ProviderPath = $script:answer; Provider = [pscustomobject]@{ Name = 'FileSystem' } } }\n"
            "if (Resolve-LocalPath 'X:\\installer.toml') { throw 'unc resolved' }\n"
            "if (Resolve-LocalPath 'installer.toml') { throw 'unc resolved from a relative path' }\n"
            "$script:answer = 'C:\\work\\installer.toml'\n"
            "if ((Resolve-LocalPath 'installer.toml') -ne 'C:\\work\\installer.toml') { throw 'local path refused' }\n"
        )
        result = self.powershell(snippet, "Resolve-LocalPath", "Get-DriveKind", "Test-LocalDrive")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_an_extracted_folder_swapped_for_a_junction_gets_nothing_outside(self) -> None:
        inside = self.base / "inside3"
        outside = self.base / "outside3"
        inside.mkdir()
        outside.mkdir()
        probe = inside / "probe"
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(probe), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        os.rmdir(probe)
        package = self.base / "swap.zip"
        with zipfile.ZipFile(package, "w") as archive:
            archive.writestr("ads-launcher.exe", b"launcher")
            archive.writestr("sub/a.txt", b"a")
            archive.writestr("other.txt", b"o")
            archive.mkdir("sub/nested/dir")
            archive.writestr("sub/nested/b.txt", b"b")
        destination = inside / "ads-x"
        # Once sub/a.txt is closed, another principal tries to replace sub with a junction to outside.
        snippet = (
            "Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem\n"
            "$script:original = ${function:Assert-HandleInside}\n"
            "$script:swap = 'not tried'\n"
            "function Assert-HandleInside { param($Handle, [string] $Root)\n"
            "  & $script:original $Handle $Root\n"
            "  if ($script:swap -eq 'not tried' -and (Get-HandlePath $Handle.DangerousGetHandle()).EndsWith('\\other.txt')) {\n"
            "    try { [IO.Directory]::Move(\"$Root\\sub\", \"$Root\\sub-old\") } catch { $script:swap = 'refused'; return }\n"
            f"    cmd /c mklink /J \"$Root\\sub\" \"{outside}\" | Out-Null\n"
            "    $script:swap = 'done'\n"
            "  }\n"
            "}\n"
            f"try {{ Expand-Package '{package}' '{destination}' 100 100000 '{LAUNCHER_SHA}' }}\n"
            "finally { Write-Output \"swap: $script:swap\" }\n"
        )
        result = self.powershell(snippet, "*")
        self.assertIn("swap:", result.stdout, result.stderr)
        self.assertEqual(list(outside.iterdir()), [], result.stdout + result.stderr)
        self.assertIn("swap: refused", result.stdout, result.stderr)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((destination / "sub" / "nested" / "b.txt").read_bytes(), b"b")
        self.assertTrue((destination / "sub" / "nested" / "dir").is_dir())

    def test_extraction_refuses_a_folder_that_is_a_junction(self) -> None:
        inside = self.base / "inside4"
        outside = self.base / "outside4"
        inside.mkdir()
        outside.mkdir()
        made = subprocess.run(["cmd", "/c", "mklink", "/J", str(inside / "sub"), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a junction here")
        snippet = (
            f"$root = '{inside}'; $locks = @{{}}\n"
            "try { New-ExtractFolder $root 'sub\\nested' $locks } finally { $locks.Values | ForEach-Object { $_.Dispose() } }\n"
        )
        result = self.powershell(snippet, "*")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("bootstrap blocked", result.stdout + result.stderr)
        self.assertEqual(list(outside.iterdir()), [])

    def test_refuses_a_version_the_packager_refuses(self) -> None:
        folder = self.source / "prerelease"
        for index, bad in enumerate(("0.1.0.", "0.1..0", "0.1.0-dev..1", "01.2.3")):
            with self.subTest(version=bad):
                for suffix in (".zip", ".update.json", ".update.json.sig"):
                    shutil.copy(folder / f"ads-{VERSION}{suffix}", folder / f"ads-{bad}{suffix}")
                target = self.work / f"t{index}"
                args = [SHELL, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT), "-Version", bad,
                        "-Target", str(target), "-PublicKey", str(self.key), "-Source", str(self.source),
                        "-Mode", "download", "-LauncherSha256", LAUNCHER_SHA]
                result = subprocess.run(args, capture_output=True, text=True, encoding="utf-8",
                                        errors="replace", timeout=120)
                self.assert_refused(result, "semantic version")
                self.assertFalse(target.exists())

    def test_version_check_matches_the_packager(self) -> None:
        sys.path.insert(0, str(ROOT / "tools" / "package"))
        try:
            import build_package
        finally:
            sys.path.pop(0)
        samples = ["0.1.0", "0.1.0-dev.1", "1.2.3+build.5", "1.2.3-rc.1+b", "1.2.3+" + "a" * 58,
                   "1.2.3+" + "a" * 59, "0.1.0.", "0.1..0", "1.2", "01.2.3", "1.2.3-01", "1.2.3-",
                   "1.2.3+", "1.2.3-a..b", "1.2.3\n", "v1.2.3", "1.2.3-0a", "1.2.3-x-y"]
        expected = []
        for sample in samples:
            try:
                build_package.check_version(sample)
                expected.append("1")
            except build_package.PackageError:
                expected.append("0")
        literals =", ".join('"' + s.replace("\n", "`n") + '"' for s in samples)
        snippet = f"(@({literals}) | ForEach-Object {{ if (Test-PackageVersion $_) {{ '1' }} else {{ '0' }} }}) -join ''\n"
        result = self.powershell(snippet, "Test-PackageVersion")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.strip(), "".join(expected))

    def test_workflow_filter_lists_each_path_once(self) -> None:
        text = (ROOT / ".github" / "workflows" / "clean-pc.yml").read_text(encoding="utf-8")
        paths = re.findall(r'(?m)^\s+- "([^"]+)"$', text)
        self.assertEqual(len(paths), len(set(paths)), paths)


class BootstrapDefaultsTests(unittest.TestCase):
    def test_every_bootstrap_key_has_a_default_and_an_explanation(self) -> None:
        lines = DEFAULTS.read_text(encoding="utf-8").splitlines()
        for key in ("bootstrap_source", "bootstrap_mode", "bootstrap_max_asset_bytes",
                    "bootstrap_max_entries", "bootstrap_max_extracted_bytes"):
            index = next(i for i, line in enumerate(lines) if line.startswith(f"{key} = "))
            self.assertTrue(lines[index - 1].startswith("#") or lines[index - 2].startswith("#"), key)
        self.assertIn('bootstrap_mode = "check"', lines)


if __name__ == "__main__":
    unittest.main()
