"""Draft release: the workflow's draft step, run against a stand-in for the GitHub CLI."""

import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_draft_testkit import ARCHIVE, MANIFEST, REPO, SHA, SIGNATURE, SORT_DOUBLE, VERSION, run_script  # noqa: E402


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
