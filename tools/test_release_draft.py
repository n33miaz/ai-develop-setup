"""Draft release: tag and asset names, workflow contract, signing with a fixture key and draft creation."""

import base64
import contextlib
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import tomllib
import unittest
import zipfile
import zlib
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release  # noqa: E402
from build_package_testkit import LAUNCHER_REFUSED  # noqa: E402
from test_release import CONFIG  # noqa: E402
from workflow_testkit import ROOT, WORKFLOWS, bash_path, run_bodies, workflow_jobs, write_grants  # noqa: E402

WORKFLOW = WORKFLOWS / "release-draft.yml"
SHA = "0123456789abcdef0123456789abcdef01234567"
REPO = "example/project"
VERSION = "0.1.0-rc.1"
ARCHIVE, MANIFEST, SIGNATURE = (f"ads-{VERSION}{suffix}" for suffix in (".zip", ".update.json", ".update.json.sig"))
SUFFIX_CASES = ROOT / "crates" / "launcher" / "tests" / "fixtures" / "signature-suffixes.toml"
# Write scopes of each job; every other job has none.
WRITES = {"sign": ["id-token", "attestations"], "draft": ["contents"]}
ASSET_NAME = r"^[A-Za-z0-9][A-Za-z0-9._-]*$"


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


class DraftWorkflowContractTest(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOW)

    def test_manual_trigger_with_a_tag_and_read_only_default(self):
        on = self.header.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertEqual(re.findall(r"(?m)^  (\w+):", on), ["workflow_dispatch"])
        self.assertIn("      tag:\n", on)
        self.assertIn("permissions:\n  contents: read\n", self.header)
        self.assertEqual(write_grants(self.header), [])

    def test_jobs_and_order(self):
        self.assertEqual(list(self.jobs), ["plan", "preflight", "build", "sign", "draft"])
        for name in ("plan", "preflight"):
            self.assertIn("    if: github.ref == 'refs/heads/develop'\n", self.jobs[name])
        self.assertIn("    needs: [plan, preflight]\n", self.jobs["build"])
        self.assertIn("    needs: [plan, build]\n", self.jobs["sign"])
        self.assertIn("    needs: [plan, sign]\n", self.jobs["draft"])
        self.assertIn("    if: needs.plan.outputs.mode == 'create'\n", self.jobs["draft"])

    def test_build_reuses_the_package_workflow_at_the_planned_commit(self):
        build = self.jobs["build"]
        self.assertIn("    uses: ./.github/workflows/package.yml\n", build)
        self.assertIn("      ref: ${{ needs.plan.outputs.sha }}\n", build)
        self.assertIn("      version: ${{ needs.plan.outputs.version }}\n", build)
        package = (WORKFLOWS / "package.yml").read_text(encoding="utf-8")
        self.assertIn("  workflow_call:\n", package)
        self.assertIn("          ref: ${{ inputs.ref }}\n", package)
        self.assertIn("name: package-windows\n", package)
        self.assertEqual(package.count("          ref: ${{ inputs.ref }}\n"), 2)
        self.assertEqual(package.count("actions/checkout@"), 2)

    def test_plan_resolves_the_commit_before_reading_the_signature_suffix_from_it(self):
        plan_job = self.jobs["plan"]
        self.assertLess(plan_job.index('echo "sha=$sha"'), plan_job.index("tools/release.py draft"))
        self.assertLess(plan_job.index('git show "$sha:defaults/installer.toml"'), plan_job.index("tools/release.py draft"))
        self.assertIn('--installer-config "$installer"', plan_job)

    def test_only_the_sign_job_attests_only_the_draft_job_writes_and_none_of_the_key_or_write_jobs_runs_repository_code(self):
        for name, job in self.jobs.items():
            with self.subTest(job=name):
                self.assertEqual(write_grants(job), WRITES.get(name, []))
        for name in ("preflight", "sign", "draft"):
            job = self.jobs[name]
            with self.subTest(job=name):
                self.assertNotIn("actions/checkout", job)
                self.assertNotRegex(job, r"\bpython")
                self.assertNotIn("tools/", job)
                for action in re.findall(r"(?m)^ +(?:- )?uses: (\S+)", job):
                    self.assertRegex(action, r"^actions/((download|upload)-artifact|attest)@[0-9a-f]{40}$")

    def test_key_reaches_only_the_preflight_and_sign_jobs_of_the_signing_environment(self):
        for name, job in self.jobs.items():
            with self.subTest(job=name):
                holds = name in ("preflight", "sign")
                self.assertEqual("secrets." in job, holds)
                self.assertEqual("    environment: update-signing\n" in job, holds)
        self.assertEqual(re.findall(r"secrets\.(\w+)", self.text), ["UPDATE_SIGNING_KEY"] * 2)
        self.assertNotIn("secrets: inherit", self.text)

    def test_key_jobs_get_only_the_permissions_they_use(self):
        self.assertIn("    permissions: {}\n", self.jobs["preflight"])
        self.assertIn(
            "    permissions:\n      id-token: write\n      attestations: write\n    env:\n", self.jobs["sign"]
        )

    def test_every_signed_asset_is_attested_before_it_leaves_the_sign_job(self):
        self.assertEqual(self.text.count("actions/attest@"), 1)
        sign = self.jobs["sign"]
        attest = sign[sign.index("actions/attest@"):sign.index("actions/upload-artifact@")]
        self.assertIn("          subject-path: assets/*\n", attest)
        self.assertNotIn("if:", attest)
        self.assertNotIn("continue-on-error", sign)
        self.assertLess(sign.index("openssl pkeyutl -verify"), sign.index("actions/attest@"))

    def test_trusted_keys_come_from_the_planned_commit(self):
        self.assertIn("      trusted_keys: ${{ steps.plan.outputs.trusted_keys }}\n", self.jobs["plan"])
        self.assertIn('git show "$sha:defaults/release-keys.toml"', self.jobs["plan"])
        self.assertIn("      TRUSTED_KEYS: ${{ needs.plan.outputs.trusted_keys }}\n", self.jobs["sign"])

    def test_release_is_only_ever_a_draft(self):
        draft = self.jobs["draft"]
        self.assertEqual(draft.count("gh release create"), 1)
        self.assertIn('flags=(--draft --target "$SHA"', draft)
        for publish in ("gh release edit", "--draft=false", "draft=false", "-X PATCH", "--method PATCH", "-X POST"):
            self.assertNotIn(publish, self.text)
        self.assertIn('[ "$found" != "true $expected" ]', draft)

    def test_sign_and_draft_check_asset_names_with_the_pattern_the_planner_is_tested_against(self):
        for name in ("sign", "draft"):
            with self.subTest(job=name):
                self.assertIn(f"name='{ASSET_NAME}'", self.jobs[name])

    def test_no_expression_inside_scripts(self):
        for name, job in self.jobs.items():
            for body in run_bodies(job):
                with self.subTest(job=name):
                    self.assertNotIn("${{", body)


def script(job):
    _, jobs = workflow_jobs(WORKFLOW)
    return textwrap.dedent(list(run_bodies(jobs[job]))[-1])


PYTHON3_DOUBLE = 'python3() { "$ADS_TEST_PYTHON" "$@"; }; '
# Outside the C locale, orders lines as a dictionary does, without punctuation or case, on any machine.
SORT_DOUBLE = r'''
unset LC_ALL
sort() {
    if [ "${LC_ALL-}" = C ]; then command sort "$@"; return; fi
    sed -E 'h;s/[^A-Za-z0-9]//g;G;s/\n/\t/' | LC_ALL=C command sort -f -t $'\t' -k1,1 | cut -f2-
}
'''


def run_script(job, folder, env, doubles=""):
    # From a file, as the runner does: a Windows command line would halve the double backslashes.
    with tempfile.TemporaryDirectory() as scratch:
        step = Path(scratch) / "step.sh"
        step.write_text(PYTHON3_DOUBLE + doubles + script(job), encoding="utf-8", newline="\n")
        return subprocess.run(
            [bash_path(), step.as_posix()], cwd=folder,
            env=dict(os.environ, ADS_TEST_PYTHON=sys.executable, **env), capture_output=True,
            encoding="utf-8",
        )


@unittest.skipUnless(shutil.which("git"), "needs git")
class PlanStepTest(unittest.TestCase):
    """Runs the plan step in a small repository whose key list changes between the tag and develop."""

    OLD, NEW, REVOKED = (bytes([value]) * 32 for value in (1, 2, 3))

    def setUp(self):
        self.repo = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.repo / "tmp").mkdir()
        for name in ("tools/release.py", "defaults/release.toml", "defaults/installer.toml"):
            (self.repo / name).parent.mkdir(exist_ok=True)
            shutil.copy(ROOT / name, self.repo / name)
        self.git("init", "-q")

    def git(self, *args):
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false",
                    "-c", "core.hooksPath=none")
        return subprocess.run(["git", *identity, *args], cwd=self.repo, check=True, capture_output=True,
                              encoding="utf-8").stdout.strip()

    def commit(self, trusted, revoked=()):
        lists = [json.dumps([base64.b64encode(key).decode() for key in keys]) for keys in (trusted, revoked)]
        self.commit_text('source = "embedded"\ntrusted = %s\nrevoked = %s\n' % tuple(lists))

    def commit_text(self, text):
        (self.repo / "defaults" / "release-keys.toml").write_text(text, encoding="utf-8")
        self.git("add", "tools", "defaults")
        self.git("commit", "-q", "-m", "x")

    def plan(self):
        env = dict(TAG="v0.1.0", GITHUB_SHA=self.git("rev-parse", "HEAD"), RUNNER_TEMP="tmp", GITHUB_OUTPUT="output")
        result = run_script("plan", self.repo, env)
        output = self.repo / "output"
        lines = output.read_text(encoding="utf-8").splitlines() if output.exists() else []
        return result, dict(line.split("=", 1) for line in lines)

    def test_lists_the_keys_of_the_tag_commit_not_of_develop(self):
        self.commit([self.OLD])
        self.git("tag", "v0.1.0")
        tagged = self.git("rev-parse", "HEAD")
        self.commit([self.NEW])
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((outputs["sha"], outputs["trusted_keys"]), (tagged, self.OLD.hex()))

    def test_lists_every_trusted_key_and_no_revoked_one(self):
        self.commit([self.OLD, self.NEW], [self.REVOKED])
        result, outputs = self.plan()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs["trusted_keys"], f"{self.OLD.hex()} {self.NEW.hex()}")

    def test_unusable_key_list_stops_the_plan(self):
        for name, text in (
            ("empty", "trusted = []\nrevoked = []\n"),
            ("missing", "revoked = []\n"),
            ("short key", 'trusted = ["AAAA"]\nrevoked = []\n'),
            ("not base64", 'trusted = ["%s"]\nrevoked = []\n' % ("!" * 44)),
            ("trusted and revoked", 'trusted = ["{0}"]\nrevoked = ["{0}"]\n'.format(
                base64.b64encode(self.OLD).decode())),
            ("not toml", "trusted ="),
        ):
            with self.subTest(case=name):
                self.commit_text(text)
                result, outputs = self.plan()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("::error::", result.stdout)
                self.assertNotIn("trusted_keys", outputs)


def repack(files, archived=None, edit=lambda raw: raw, **header):
    """Replaces the package with one whose manifests agree on `files`; the archive may hold or keep something else."""
    def change(folder):
        package = folder / "package"
        archive = package / f"ads-{VERSION}.zip"
        with zipfile.ZipFile(archive, "w") as target:
            for path, data in archived or files:
                target.writestr(path, data)
        raw = edit(archive.read_bytes())
        archive.write_bytes(raw)
        listed = [{"path": path, "sha256": hashlib.sha256(data).hexdigest()} for path, data in files]
        (package / f"ads-{VERSION}.manifest.json").write_text(json.dumps(
            {"version": VERSION, "archive": {"sha256": hashlib.sha256(raw).hexdigest()}, "files": listed}
        ), encoding="utf-8")
        update = json.loads((package / MANIFEST).read_text(encoding="utf-8"))
        update.update(header, files=[dict(item, sha256="sha256:" + item["sha256"]) for item in listed])
        (package / MANIFEST).write_text(json.dumps(update), encoding="utf-8")
    return change


def rewrite(old, new):
    """Replaces the first `old` in the raw update manifest, keeping spellings that json.dumps would normalize."""
    def change(folder):
        path = folder / "package" / MANIFEST
        text = path.read_text(encoding="utf-8")
        if old not in text:
            raise AssertionError(f"{old!r} is not in the update manifest")
        path.write_text(text.replace(old, new, 1), encoding="utf-8", newline="\n")
    return change


def openssl_with_ed25519():
    if not shutil.which("openssl"):
        return False
    with tempfile.TemporaryDirectory() as folder:
        result = subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ed25519", "-out", "k.pem"], cwd=folder, capture_output=True
        )
        return result.returncode == 0


@unittest.skipUnless(openssl_with_ed25519() and shutil.which("unzip"), "needs openssl with Ed25519 and unzip")
class SignStepTest(unittest.TestCase):
    """Runs the sign step over a package built from the fixture, with a throwaway key."""

    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory()
        root = Path(cls.scratch.name)
        subprocess.run(
            [sys.executable, str(ROOT / "tools/package/build_package.py"), "build",
             "--source", str(ROOT / "tools/package/fixture"), "--version", VERSION, "--out", str(root / "built"),
             "--commit", SHA, "--created-at", "2026-12-06T00:00:00Z"],
            check=True, capture_output=True,
        )
        for name, args in (
            ("ed25519.pem", ["-algorithm", "ed25519"]),
            ("p256.pem", ["-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"]),
        ):
            subprocess.run(["openssl", "genpkey", *args, "-out", name], cwd=root, check=True, capture_output=True)

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def key(self, name):
        return (Path(self.scratch.name) / name).read_text(encoding="utf-8")

    def public_hex(self, name):
        der = subprocess.run(["openssl", "pkey", "-in", name, "-pubout", "-outform", "DER"], cwd=self.scratch.name,
                             check=True, capture_output=True).stdout
        return der[-32:].hex()

    def sign(self, key, drop=None, tamper=None, trusted=None, doubles=""):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        shutil.copytree(Path(self.scratch.name) / "built", folder / "package")
        if drop:
            (folder / "package" / drop).unlink()
        if tamper:
            tamper(folder)
        (folder / "tmp").mkdir()
        env = dict(
            MODE="create", VERSION=VERSION, SHA=SHA, ARCHIVE=ARCHIVE, MANIFEST=MANIFEST, SIGNATURE=SIGNATURE,
            SIGNING_KEY=key, RUNNER_TEMP="tmp", GITHUB_STEP_SUMMARY="summary",
            TRUSTED_KEYS=self.public_hex("ed25519.pem") if trusted is None else trusted,
        )
        return run_script("sign", folder, env, doubles), folder

    def test_signature_verifies_against_the_exact_manifest_bytes(self):
        key = self.key("ed25519.pem")
        result, folder = self.sign(key)
        self.assertEqual(result.returncode, 0, result.stderr)
        assets = folder / "assets"
        self.assertEqual(sorted(path.name for path in assets.iterdir()), sorted([ARCHIVE, MANIFEST, SIGNATURE]))
        self.assertEqual((assets / MANIFEST).read_bytes(), (folder / "package" / MANIFEST).read_bytes())
        self.assertEqual((assets / ARCHIVE).read_bytes(), (folder / "package" / ARCHIVE).read_bytes())
        text = (assets / SIGNATURE).read_text(encoding="ascii")
        self.assertRegex(text, r"^[A-Za-z0-9+/]+={0,2}\n$")
        signature = base64.b64decode(text.rstrip("\n"), validate=True)
        self.assertEqual(len(signature), 64)

        summary = (folder / "summary").read_text(encoding="utf-8")
        public = base64.b64decode(re.search(r"Public key \(base64\): `([^`]+)`", summary)[1])
        self.assertEqual(len(public), 32)
        self.assertIn(f"Public key SHA-256: `{hashlib.sha256(public).hexdigest()}`", summary)
        try:
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        except ImportError:
            pass
        else:
            Ed25519PublicKey.from_public_bytes(public).verify(signature, (assets / MANIFEST).read_bytes())

        body = "".join(key.strip().splitlines()[1:-1])
        self.assertNotIn(body, result.stdout + result.stderr + summary)
        self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])

    def test_missing_or_wrong_key_signs_nothing(self):
        for name, key in (("empty", ""), ("text", "not a key"), ("p256", self.key("p256.pem"))):
            with self.subTest(key=name):
                result, folder = self.sign(key)
                self.assertEqual(result.returncode, 1)
                self.assertIn("nothing was signed", result.stdout)
                self.assertFalse((folder / "assets" / SIGNATURE).exists())
                self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])

    def test_key_outside_the_trusted_list_signs_nothing(self):
        trusted, other = self.public_hex("ed25519.pem"), "ab" * 32
        for name, keys in (("other key", other), ("no key", ""), ("part of the key", trusted[:62]),
                           ("key inside a longer word", trusted + "00"), ("pattern", "*")):
            with self.subTest(case=name):
                result, folder = self.sign(self.key("ed25519.pem"), trusted=keys)
                self.assertEqual(result.returncode, 1)
                self.assertIn("nothing was signed", result.stdout)
                self.assertFalse((folder / "assets" / SIGNATURE).exists())
                self.assertFalse((folder / "summary").exists())
                self.assertEqual(list((folder / "tmp").glob("*/key.pem")), [])
        result, _ = self.sign(self.key("ed25519.pem"), trusted=f"{other} {trusted}")
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_inconsistent_package_signs_nothing(self):
        def replace_manifest(folder):
            (folder / "package" / f"ads-{VERSION}.update.json").write_text("{}")

        def other_commit(folder):
            path = folder / "package" / f"ads-{VERSION}.update.json"
            path.write_text(path.read_text().replace(SHA, "f" * 40))

        def other_archive(folder):
            (folder / "package" / f"ads-{VERSION}.zip").write_bytes(b"not the built archive")

        def edited(edit):
            def change(folder):
                path = folder / "package" / f"ads-{VERSION}.update.json"
                data = json.loads(path.read_text(encoding="utf-8"))
                edit(data)
                path.write_text(json.dumps(data), encoding="utf-8")
            return change

        for name, change in (("empty manifest", replace_manifest), ("other commit", other_commit),
                             ("other archive", other_archive),
                             ("extra key", edited(lambda data: data.update(extra=1))),
                             ("missing field", edited(lambda data: data.pop("created_at"))),
                             ("extra file key", edited(lambda data: data["files"][0].update(mode=1)))):
            with self.subTest(case=name):
                result, folder = self.sign(self.key("ed25519.pem"), tamper=change)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertFalse((folder / "assets").exists())

    def assert_refused(self, tamper, message):
        result, folder = self.sign(self.key("ed25519.pem"), tamper=tamper)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn(message, result.stdout)
        self.assertNotIn("jq: error", result.stderr)
        self.assertFalse((folder / "assets").exists())

    def test_unreadable_archive_entry_signs_nothing(self):
        # The bytes match the manifest, but the wrong CRC makes unzip fail after writing them.
        data = b"daemon"
        crc = zlib.crc32(data).to_bytes(4, "little")
        self.assert_refused(repack([("ads-daemon.exe", data)], edit=lambda raw: raw.replace(crc, bytes(4))),
                            "the archive entry ads-daemon.exe cannot be read")

    def test_archive_entries_outside_the_manifest_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for name, archived in (("extra", files + [("extra.txt", b"extra")]), ("other content", [("ads-daemon.exe", b"x")]),
                               ("wildcard", [("ads-*.exe", b"daemon")]), ("missing", [("other.exe", b"daemon")])):
            with self.subTest(case=name):
                self.assert_refused(repack(files, archived), "the archive entries do not match the update manifest")

    def test_entry_names_the_launcher_accepts_are_read_literally(self):
        names = ("-x", "-dash.txt", "ads-daemon.exe", "a..b/..c", ".con", "com10", "bin/console.txt", "a" * 255,
                 "dir/" + "b" * 255, "c/" + "d" * 128 + "/" + "e" * 129)
        result, folder = self.sign(self.key("ed25519.pem"), tamper=repack([(name, name.encode()) for name in names]))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((folder / "assets" / SIGNATURE).exists())

    def test_manifest_values_with_a_trailing_newline_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for name, change in (("build", repack(files, build=f"dev-20261206-{SHA[:12]}\n")),
                             ("created_at", repack(files, created_at="2026-12-06T00:00:00Z\n")),
                             ("path", repack([("ads-daemon.exe\n", b"daemon")]))):
            with self.subTest(field=name):
                self.assert_refused(change, "does not follow the update-manifest contract")

    def test_manifests_holding_more_than_one_document_sign_nothing(self):
        def prefixed(name, document):
            def change(folder):
                path = folder / "package" / name
                path.write_bytes(document + b"\n" + path.read_bytes())
            return change

        for name, message in ((MANIFEST, "does not follow the update-manifest contract"),
                              (f"ads-{VERSION}.manifest.json", "does not describe this archive and version")):
            with self.subTest(file=name):
                self.assert_refused(prefixed(name, b'{"files":[]}'), message)

    def test_version_that_is_not_the_integer_1_signs_nothing(self):
        for value in ("1.0", "1e0", "10E-1", "01", "2", '"1"'):
            with self.subTest(version=value):
                self.assert_refused(rewrite('"version": 1', f'"version": {value}'),
                                    "does not follow the update-manifest contract")

    def test_integer_version_is_signed_whatever_the_spacing(self):
        for value in ('"version":1', '"version" \t\n:\r\n 1 \n'):
            with self.subTest(version=value):
                result, _ = self.sign(self.key("ed25519.pem"), tamper=rewrite('"version": 1', value))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_byte_order_mark_signs_nothing(self):
        for start in ("\ufeff{", "\ufeff \n{"):
            with self.subTest(start=start):
                self.assert_refused(rewrite("{", start), "does not follow the update-manifest contract")

    def test_blanks_before_the_manifest_are_signed(self):
        result, _ = self.sign(self.key("ed25519.pem"), tamper=rewrite("{", " \t\r\n{"))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_repeated_keys_sign_nothing(self):
        # jq keeps the last value, so the valid one comes last; the launcher refuses any repetition.
        for name, old, new in (
            ("version", "{", '{"version": 1,'),
            ("other value", "{", '{"commit": "other",'),
            ("escaped name", "{", r'{"\u0062uild": "other",'),
            ("empty list", "{", '{"files": [],'),
            ("object value", "{", '{"build": {"a": 1},'),
            ("file path", '"path":', '"path": "other", "path":'),
            ("file hash", '"sha256":', '"sha256": null, "sha256":'),
        ):
            with self.subTest(case=name):
                self.assert_refused(rewrite(old, new), "does not follow the update-manifest contract")

    def test_created_at_that_is_not_a_real_time_signs_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for value in ("2026-02-29T00:00:00Z", "2100-02-29T00:00:00Z", "2026-04-31T00:00:00Z",
                      "2026-00-01T00:00:00Z", "2026-13-01T00:00:00Z", "2026-01-00T00:00:00Z",
                      "2026-01-01T24:00:00Z", "2026-01-01T00:60:00Z", "2026-01-01T22:59:60Z"):
            with self.subTest(created_at=value):
                self.assert_refused(repack(files, created_at=value), "does not follow the update-manifest contract")

    def test_created_at_the_launcher_accepts_is_signed(self):
        files = [("ads-daemon.exe", b"daemon")]
        for value in ("2028-02-29T00:00:00Z", "2000-02-29T00:00:00Z", "2026-12-31T23:59:60.5Z"):
            with self.subTest(created_at=value):
                result, _ = self.sign(self.key("ed25519.pem"), tamper=repack(files, created_at=value))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_archive_directory_entries_sign_nothing(self):
        files = [("ads-daemon.exe", b"daemon")]
        for entry in ("bin/", "../escape/"):
            with self.subTest(entry=entry):
                self.assert_refused(repack(files, files + [(entry, b"")]),
                                    "the archive entries do not match the update manifest")

    def test_paths_the_launcher_refuses_sign_nothing(self):
        cases = [[path] for path in LAUNCHER_REFUSED]
        cases += [["bin/../daemon"], ["/daemon"], ["a b"], ["ads-[d]aemon.exe"], ["a" * 261], ["bin/DAEMON", "bin/daemon"]]
        for paths in cases:
            with self.subTest(paths=paths):
                self.assert_refused(repack([(path, b"daemon") for path in paths]),
                                    "does not follow the update-manifest contract")

    def test_path_that_is_both_file_and_folder_signs_nothing(self):
        for paths in (["bin", "bin/daemon"], ["a/b/c/d", "a/b"], ["BIN", "bin/daemon"]):
            with self.subTest(paths=paths):
                self.assert_refused(repack([(path, b"daemon") for path in paths]),
                                    "does not follow the update-manifest contract")

    def test_paths_that_only_share_leading_text_are_signed(self):
        names = ("bin", "bin-x/daemon", "bin.d/daemon", "binary", "lib/bin/daemon", "lib/bin.txt")
        result, _ = self.sign(self.key("ed25519.pem"), tamper=repack([(name, b"daemon") for name in names]))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_path_component_longer_than_windows_allows_signs_nothing(self):
        for path in ("a" * 256, "bin/" + "a" * 256, "a" * 256 + "/b"):
            with self.subTest(length=len(path)):
                self.assert_refused(repack([(path, b"daemon")]), "does not follow the update-manifest contract")

    def test_file_comparison_does_not_depend_on_the_locale(self):
        files = [(name, name.encode()) for name in ("ads", "ads.exe", "ads-cli.exe", "README.txt")]
        result, _ = self.sign(self.key("ed25519.pem"), tamper=repack(files), doubles=SORT_DOUBLE)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_package_file_signs_nothing(self):
        result, folder = self.sign(self.key("ed25519.pem"), drop=MANIFEST)
        self.assertEqual(result.returncode, 1)
        self.assertIn("did not produce", result.stdout)
        self.assertFalse((folder / "assets").exists())


GH_DOUBLE = r'''
gh() {
    printf '%s\n' "$*" >> calls
    case "$*" in
        "api --paginate repos/example/project/releases?per_page=100 --jq .[].tag_name")
            cat existing-tags.txt ;;
        "api repos/example/project/git/ref/tags/$TAG --jq "*)
            if [ -f created ] && [ -f tag-ref-after.txt ]; then cat tag-ref-after.txt; return; fi
            if [ -f tag-ref.txt ]; then cat tag-ref.txt; return; fi
            cat tag-error.txt >&2
            return 1 ;;
        "release create "*) touch created ;;
        "api --paginate repos/example/project/releases?per_page=100")
            if [ -f created ]; then cat listing.json; else echo '[]'; fi ;;
        *) echo "unexpected gh call: $*" >&2; return 1 ;;
    esac
}
sleep() { echo "sleep $1" >> calls; }
'''


@unittest.skipUnless(shutil.which("jq"), "needs jq")
class DraftStepTest(unittest.TestCase):
    def run_step(self, existing=(), tag_ref=None, tag_error="gh: Not Found (HTTP 404)", listing=None,
                 drop=None, prerelease="yes", extra=None, tag_ref_after=None, target=SHA, doubles=""):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        assets = folder / "assets"
        assets.mkdir()
        for index, name in enumerate((ARCHIVE, MANIFEST, SIGNATURE, extra)):
            if name and name != drop:
                (assets / name).write_bytes(b"x" * (index + 1))
        (folder / "existing-tags.txt").write_text("".join(tag + "\n" for tag in existing))
        if tag_ref is not None:
            (folder / "tag-ref.txt").write_text(tag_ref + "\n")
        (folder / "tag-error.txt").write_text(tag_error + "\n")
        if tag_ref_after is not None:
            (folder / "tag-ref-after.txt").write_text(tag_ref_after + "\n")
        if listing is None:
            listing = [[{"tag_name": "v0.0.9", "draft": False, "assets": []}],
                       [{"tag_name": f"v{VERSION}", "draft": True, "target_commitish": target, "assets": [
                           {"name": name, "size": index + 1} for index, name in enumerate((ARCHIVE, MANIFEST, SIGNATURE))
                       ]}]]
        (folder / "listing.json").write_text("".join(json.dumps(page) for page in listing))
        env = dict(
            REPO=REPO, TAG=f"v{VERSION}", VERSION=VERSION, SHA=SHA, PRERELEASE=prerelease, ARCHIVE=ARCHIVE,
            MANIFEST=MANIFEST, SIGNATURE=SIGNATURE, WAIT_ATTEMPTS="3", WAIT_INTERVAL_SECONDS="2",
            GITHUB_STEP_SUMMARY="summary",
        )
        result = run_script("draft", folder, env, GH_DOUBLE + doubles)
        calls = (folder / "calls").read_text().splitlines() if (folder / "calls").exists() else []
        return result, calls

    def creates(self, calls):
        return [call for call in calls if call.startswith("release create ")]

    def test_creates_a_draft_on_the_built_commit_with_the_three_assets(self):
        result, calls = self.run_step()
        self.assertEqual(result.returncode, 0, result.stderr)
        [create] = self.creates(calls)
        self.assertTrue(create.startswith(f"release create v{VERSION} --repo {REPO} --draft --target {SHA} "), create)
        self.assertTrue(create.endswith(f"--prerelease assets/{ARCHIVE} assets/{MANIFEST} assets/{SIGNATURE}"))

    def test_asset_comparison_does_not_depend_on_the_locale(self):
        result, _ = self.run_step(doubles=SORT_DOUBLE)
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_stable_version_is_not_marked_prerelease(self):
        result, calls = self.run_step(prerelease="no")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("--prerelease", self.creates(calls)[0])

    def test_existing_tag_must_point_to_the_built_commit(self):
        result, calls = self.run_step(tag_ref=f"commit {SHA}")
        self.assertEqual(result.returncode, 0, result.stderr)
        for ref in (f"commit {'f' * 40}", f"tag {SHA}"):
            with self.subTest(ref=ref):
                result, calls = self.run_step(tag_ref=ref)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(self.creates(calls), [])

    def test_tag_moved_during_the_run_fails_after_the_draft_is_created(self):
        for ref in (f"commit {'f' * 40}", f"tag {SHA}"):
            with self.subTest(ref=ref):
                result, calls = self.run_step(tag_ref=f"commit {SHA}", tag_ref_after=ref)
                self.assertEqual(result.returncode, 1)
                self.assertIn("now points to", result.stdout)

    def test_draft_without_a_tag_must_target_the_built_commit(self):
        result, _ = self.run_step(target="f" * 40)
        self.assertEqual(result.returncode, 1)
        self.assertIn("targets", result.stdout)
        result, _ = self.run_step(tag_ref=f"commit {SHA}", tag_ref_after=f"commit {SHA}", target="develop")
        self.assertEqual(result.returncode, 0, result.stdout)

    def test_failed_tag_query_creates_nothing(self):
        result, calls = self.run_step(tag_error="gh: Server Error (HTTP 502)")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.creates(calls), [])

    def test_existing_release_or_draft_for_the_tag_creates_nothing(self):
        result, calls = self.run_step(existing=["v0.0.9", f"v{VERSION}"])
        self.assertEqual(result.returncode, 1)
        self.assertIn("already has a release", result.stdout)
        self.assertEqual(self.creates(calls), [])

    def test_missing_or_extra_asset_stops_before_any_call(self):
        for change in ({"drop": SIGNATURE}, {"extra": "other.txt"}):
            with self.subTest(change=change):
                result, calls = self.run_step(**change)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(calls, [])

    def test_created_release_that_is_not_the_expected_draft_fails(self):
        assets = [{"name": name, "size": index + 1} for index, name in enumerate((ARCHIVE, MANIFEST, SIGNATURE))]
        cases = {
            "published": [[{"tag_name": f"v{VERSION}", "draft": False, "assets": assets}]],
            "missing asset": [[{"tag_name": f"v{VERSION}", "draft": True, "assets": assets[:2]}]],
            "other size": [[{"tag_name": f"v{VERSION}", "draft": True, "assets": [dict(assets[0], size=9)] + assets[1:]}]],
            "duplicate": [[{"tag_name": f"v{VERSION}", "draft": True, "assets": assets}] * 2],
        }
        for name, listing in cases.items():
            with self.subTest(case=name):
                result, _ = self.run_step(listing=listing)
                self.assertEqual(result.returncode, 1)
                self.assertIn("is not the expected draft", result.stdout)

    def test_waits_for_the_draft_to_be_listed_then_fails(self):
        result, calls = self.run_step(listing=[[]])
        self.assertEqual(result.returncode, 1)
        self.assertEqual([call for call in calls if call.startswith("sleep")], ["sleep 2", "sleep 2"])
        self.assertIn("not listed", result.stdout)

    def test_invalid_inputs_stop_before_any_call(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (folder / "assets").mkdir()
        base = dict(
            REPO=REPO, TAG=f"v{VERSION}", VERSION=VERSION, SHA=SHA, PRERELEASE="yes", ARCHIVE=ARCHIVE,
            MANIFEST=MANIFEST, SIGNATURE=SIGNATURE, WAIT_ATTEMPTS="3", WAIT_INTERVAL_SECONDS="2",
        )
        for change in ({"SHA": "abc"}, {"TAG": "v0.2.0"}, {"PRERELEASE": "maybe"}, {"WAIT_ATTEMPTS": "0"},
                       {"ARCHIVE": "../x.zip"}):
            with self.subTest(change=change):
                result = run_script("draft", folder, dict(base, **change), GH_DOUBLE)
                self.assertEqual(result.returncode, 1)
                self.assertFalse((folder / "calls").exists())


if __name__ == "__main__":
    unittest.main()
