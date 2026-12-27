"""Tests of `bootstrap.ps1`: writing into the target: no overwrite, no escape, locked folders."""
from __future__ import annotations

import os
import subprocess
import unittest
import zipfile

from bootstrap_testkit import LAUNCHER_SHA, SCRIPT, SHELL, BootstrapCase


class BootstrapTests(BootstrapCase):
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


if __name__ == "__main__":
    unittest.main()
