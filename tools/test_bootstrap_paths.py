"""Tests of `bootstrap.ps1`: which local paths the script accepts for the target, key and config."""
from __future__ import annotations

import hashlib
import shutil
import subprocess
import unittest
from pathlib import Path

from bootstrap_testkit import DEFAULTS, LAUNCHER_SHA, SCRIPT, SHELL, VERSION, BootstrapCase, snapshot


class BootstrapTests(BootstrapCase):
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


if __name__ == "__main__":
    unittest.main()
