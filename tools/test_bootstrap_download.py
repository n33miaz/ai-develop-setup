"""Tests of `bootstrap.ps1`: the download and check modes: sources, assets, versions and the launcher hash."""
from __future__ import annotations

import hashlib
import shutil
import subprocess
import sys
import unittest

from bootstrap_testkit import LAUNCHER_SHA, ROOT, SCRIPT, SHELL, VERSION, BootstrapCase, snapshot


class BootstrapTests(BootstrapCase):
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

    def test_refuses_a_linked_source_asset(self) -> None:
        asset = self.source / "prerelease" / f"ads-{VERSION}.update.json"
        asset.unlink()
        outside = self.base / "outside.json"
        outside.write_text("{}")
        made = subprocess.run(["cmd", "/c", "mklink", str(asset), str(outside)], capture_output=True)
        if made.returncode != 0:
            self.skipTest("cannot create a symbolic link here")
        self.assert_refused(self.run_script(mode="check"), "link")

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


if __name__ == "__main__":
    unittest.main()
