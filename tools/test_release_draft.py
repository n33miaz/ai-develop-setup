"""Draft release: tag and asset names, their configuration and the command line."""

import contextlib
import io
import json
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release  # noqa: E402
from release_draft_testkit import ARCHIVE, ASSET_NAME, MANIFEST, SIGNATURE, VERSION  # noqa: E402
from test_release import CONFIG  # noqa: E402
from workflow_testkit import ROOT  # noqa: E402


SUFFIX_CASES = ROOT / "crates" / "launcher" / "tests" / "fixtures" / "signature-suffixes.toml"


def plan(tag, suffix=".sig", **change):
    return release.draft_plan(dict(CONFIG, **change), tag, suffix)


class DraftConfigTest(unittest.TestCase):
    def test_shipped_defaults_create_a_draft_named_like_the_launcher_expects(self):
        config = release.load_config()
        self.assertIn(config["draft_mode"], ("create", "dry-run"))
        stem = config["draft_asset_stem"]
        self.assertEqual(release.draft_plan(config, "v0.1.0", ".sig")["archive"], stem.replace("{version}", "0.1.0") + ".zip")
        with open(ROOT / "defaults" / "installer.toml", "rb") as handle:
            suffix = tomllib.load(handle)["manifest_signature_suffix"]
        self.assertEqual(release.load_signature_suffix(), suffix)

    def test_rejects_wrong_values(self):
        for change in (
            {"draft_mode": "publish"},
            {"draft_mode": True},
            {"draft_asset_stem": "ads"},
            {"draft_asset_stem": "ads-{version}-{version}"},
            {"draft_asset_stem": "../ads-{version}"},
            {"draft_asset_stem": ".ads-{version}"},
            {"draft_asset_stem": "ads {version}"},
            {"draft_asset_stem": "ads-{version}."},
            {"draft_asset_stem": "ads-{version}.."},
            {"draft_asset_stem": "ads-{version}" + "x" * 100},
            {"draft_asset_stem": 1},
        ):
            with self.subTest(change=change), self.assertRaises(release.ConfigError):
                release.validate_config(dict(CONFIG, **change))

    def test_signature_suffix_follows_the_cases_shared_with_the_launcher(self):
        # The launcher tests read the same file: "release" and "launcher_only" are valid for it, "invalid" is not.
        with open(SUFFIX_CASES, "rb") as handle:
            cases = tomllib.load(handle)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "installer.toml"
            for group in ("release", "launcher_only", "invalid"):
                for suffix in cases[group]:
                    with open(path, "wb") as handle:
                        handle.write(b"manifest_signature_suffix = %s\n" % json.dumps(suffix).encode())
                    with self.subTest(group=group, suffix=suffix):
                        if group == "release":
                            self.assertEqual(release.load_signature_suffix(path), suffix)
                            self.assertRegex(plan("v0.1.0", suffix=suffix)["signature"], ASSET_NAME)
                        else:
                            with self.assertRaises(release.ConfigError):
                                release.load_signature_suffix(path)

    def test_signature_suffix_must_be_an_extension(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "installer.toml"
            for text in ('manifest_signature_suffix = "sig"', 'manifest_signature_suffix = ".sig/x"', "x = 1", "x ="):
                path.write_text(text, encoding="utf-8")
                with self.subTest(text=text), self.assertRaises(release.ConfigError):
                    release.load_signature_suffix(path)


class DraftPlanTest(unittest.TestCase):
    def test_names_follow_the_version_without_the_prefix(self):
        self.assertEqual(
            plan("v0.1.0-rc.1"),
            {
                "mode": "create",
                "tag": "v0.1.0-rc.1",
                "version": VERSION,
                "prerelease": "yes",
                "archive": ARCHIVE,
                "manifest": MANIFEST,
                "signature": SIGNATURE,
                "wait_attempts": 6,
                "wait_interval_seconds": 5,
            },
        )
        stable = plan("0.1.0", tag_prefix="", draft_asset_stem="product_{version}", draft_mode="dry-run")
        self.assertEqual(
            [stable[key] for key in ("mode", "version", "prerelease", "archive", "signature")],
            ["dry-run", "0.1.0", "no", "product_0.1.0.zip", "product_0.1.0.update.json.sig"],
        )

    def test_rejects_prerelease_channel_and_malformed_tags(self):
        for tag in (
            "v0.1.0-dev.20261206.1",
            "0.1.0",
            "v0.1",
            "v01.0.0",
            "v0.1.0+abc1234",
            "v0.1.0-rc.01",
            "v0.1.0\n",
            "v0.1.0-rc/1",
            "v0.1.0 ",
            "",
        ):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                plan(tag)


class DraftNameLimitsTest(unittest.TestCase):
    def test_rejects_tags_git_cannot_create(self):
        for tag in ("v0.1.0-rc.lock", "v0.1.0-lock.lock"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                plan(tag)
        self.assertEqual(plan("v0.1.0-rc.locked")["version"], "0.1.0-rc.locked")

    @unittest.skipUnless(shutil.which("git"), "needs git")
    def test_every_accepted_tag_is_a_valid_git_reference(self):
        def git_accepts(tag):
            result = subprocess.run(["git", "check-ref-format", f"refs/tags/{tag}"], capture_output=True)
            return result.returncode == 0

        for tag in ("v0.1.0", "v0.1.0-rc.1", "v1.2.3-alpha-1.x--y.0", "v0.1.0-rc.LOCK", "v0.1.0-lock.rc",
                    "v0.1.0-a.b.c.d"):
            with self.subTest(tag=tag):
                self.assertEqual(plan(tag)["tag"], tag)
                self.assertTrue(git_accepts(tag))
        for tag in ("v0.1.0-rc.lock", "v0.1.0-a.lock"):
            with self.subTest(tag=tag):
                self.assertFalse(git_accepts(tag))
                with self.assertRaises(ValueError):
                    plan(tag)

    def test_rejects_windows_reserved_asset_names(self):
        for stem in ("CON.{version}", "nul.{version}", "COM1.{version}", "lpt9.{version}"):
            with self.subTest(stem=stem), self.assertRaises(ValueError):
                plan("v0.1.0", draft_asset_stem=stem)
        self.assertEqual(plan("v0.1.0", draft_asset_stem="console-{version}")["archive"], "console-0.1.0.zip")

    def test_installer_config_path_selects_the_suffix(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "installer.toml"
            path.write_text('manifest_signature_suffix = ".asc"', encoding="utf-8")
            out = io.StringIO()
            with mock.patch.object(release, "load_config", return_value=dict(CONFIG)), contextlib.redirect_stdout(out):
                code = release.main(["draft", "--tag", "v0.1.0", "--installer-config", str(path)])
        self.assertEqual(code, 0)
        self.assertIn("signature=ads-0.1.0.update.json.asc", out.getvalue().splitlines())


class DraftCommandLineTest(unittest.TestCase):
    def run_main(self, argv, suffix=".sig"):
        out, err = io.StringIO(), io.StringIO()
        patches = (
            mock.patch.object(release, "load_config", return_value=dict(CONFIG)),
            mock.patch.object(release, "load_signature_suffix", return_value=suffix),
        )
        with patches[0], patches[1], contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = release.main(argv)
        return code, out.getvalue(), err.getvalue()

    def test_prints_the_outputs(self):
        code, out, _ = self.run_main(["draft", "--tag", "v0.1.0"])
        self.assertEqual(code, 0)
        self.assertIn("manifest=ads-0.1.0.update.json", out.splitlines())
        self.assertIn("signature=ads-0.1.0.update.json.sig", out.splitlines())

    def test_bad_tag_exits_one_and_bad_installer_config_exits_two(self):
        self.assertEqual(self.run_main(["draft", "--tag", "v0.1.0-dev.20261206.1"])[:2], (1, ""))
        broken = mock.patch.object(release, "load_signature_suffix", side_effect=release.ConfigError("x"))
        with broken, mock.patch.object(release, "load_config", return_value=dict(CONFIG)):
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(release.main(["draft", "--tag", "v0.1.0"]), 2)


if __name__ == "__main__":
    unittest.main()
