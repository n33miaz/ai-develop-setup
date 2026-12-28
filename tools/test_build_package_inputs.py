import unittest
from pathlib import Path
from unittest import mock

from build_package_testkit import PackageTestCase, build_package


class PackageTest(PackageTestCase):
    def test_unsafe_paths_and_version_are_rejected(self):
        for name in ("../x", "/abs", "a//b", "a\\b", "C:/x", "./a", ""):
            with self.assertRaises(build_package.PackageError, msg=name):
                build_package.check_entry_path(name)
        for version in ("1.0", "v1.0.0", "", "1.0.0-", "../1.0.0"):
            with self.assertRaises(build_package.PackageError, msg=version):
                build_package.check_version(version)

    def test_output_inside_source_or_non_empty_is_rejected(self):
        with self.assertRaises(build_package.PackageError):
            build_package.build(self.source, "0.1.0", self.source / "out")
        busy = self.root / "busy"
        busy.mkdir()
        (busy / "keep").write_text("x")
        with self.assertRaises(build_package.PackageError):
            build_package.build(self.source, "0.1.0", busy)

    def test_empty_source_is_rejected(self):
        empty = self.root / "empty"
        empty.mkdir()
        with self.assertRaises(build_package.PackageError):
            build_package.build(empty, "0.1.0", self.root / "o")

    def test_prerelease_leading_zeroes_are_rejected(self):
        for bad in ("1.0.0-01", "1.0.0-rc.01"):
            with self.assertRaises(build_package.PackageError, msg=repr(bad)):
                build_package.check_version(bad)
        for good in ("1.0.0-0", "1.0.0-rc.1", "1.0.0+001", "1.0.0-0a", "1.0.0-x.7.z.92"):
            build_package.check_version(good)

    def test_version_with_trailing_newline_is_rejected(self):
        with self.assertRaises(build_package.PackageError):
            build_package.check_version("1.0.0\n")

    def test_symlinked_source_is_rejected(self):
        link = self.root / "link"
        real_is_symlink, real_resolve = Path.is_symlink, Path.resolve
        fake_link = mock.patch.object(Path, "is_symlink", lambda p: p == link or real_is_symlink(p))
        fake_target = mock.patch.object(
            Path, "resolve", lambda p, *a, **k: real_resolve(self.source if p == link else p, *a, **k)
        )
        with fake_link, fake_target:
            with self.assertRaises(build_package.PackageError):
                build_package.build(link, "1.0.0", self.root / "out")
        build_package.build(self.source, "1.0.0", self.root / "out")


if __name__ == "__main__":
    unittest.main()
