"""Install-then-update rehearsal with synthetic packages; no network.

Builds two synthetic package versions (and a third with a tampered file), signs their manifests
with a throwaway test key, installs the first with the launcher, updates to the second and checks the versions folder, the `current` pointer and
that nothing outside the product folder changed. The profile is a fake one under a temporary
folder; nothing outside it is written.

    update_rehearsal.py --launcher EXE [--launcher-arg ARG ...] [--work DIR]

`--launcher-arg` values go before the launcher's own arguments, so a test can pass an interpreter
as EXE and a stub script as the argument. `--work` must be a new or empty folder; by default a
temporary one is used.
"""

import argparse
import base64
import contextlib
import json
import os
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402
import ed25519_sign  # noqa: E402
import clean_pc_check  # noqa: E402

PRODUCT = "Local/ai-develop-setup"
CREATED_AT = "2030-01-03T10:00:00Z"
FIRST, SECOND, TAMPERED = "0.0.1-dev.1", "0.0.1-dev.2", "0.0.1-dev.3"
COMMITS = {FIRST: "1" * 40, SECOND: "2" * 40, TAMPERED: "3" * 40}
TIMEOUT_SECONDS = 120
SIGNING_SEED = bytes(range(32))
KEY_FILE = "rehearsal-signing.pub"

SOURCES = {
    FIRST: {"ads-launcher.exe": b"launcher one", "bin/tool.dat": b"tool one", "old.txt": b"only in one"},
    SECOND: {"ads-launcher.exe": b"launcher two", "bin/tool.dat": b"tool one", "new.txt": b"only in two"},
    TAMPERED: {"ads-launcher.exe": b"launcher three", "bin/tool.dat": b"tool three"},
}
USER_FILES = {"User/Documents/note.txt": b"synthetic note", "Roaming/Tool/settings.ini": b"a=1"}


class RehearsalError(Exception):
    pass


def expect(condition, message):
    if not condition:
        raise RehearsalError(message)


def write_tree(root, files):
    for name, data in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def make_package(work, version, tamper=False):
    """Folder `work/packages/ads-<version>` next to its `.update.json`, as the launcher expects."""
    source = work / "sources" / version
    write_tree(source, SOURCES[version])
    out = work / "packages"
    archive, _ = build_package.build(source, version, out / f"build-{version}", COMMITS[version], CREATED_AT)
    package = out / f"ads-{version}"
    with zipfile.ZipFile(archive) as zipped:
        zipped.extractall(package)
    manifest = out / f"ads-{version}.update.json"
    manifest.write_bytes((archive.parent / f"ads-{version}.update.json").read_bytes())
    signature = ed25519_sign.sign(SIGNING_SEED, manifest.read_bytes())
    manifest.with_name(manifest.name + ".sig").write_text(base64.b64encode(signature).decode(), encoding="ascii")
    if tamper:
        (package / "bin" / "tool.dat").write_bytes(b"changed after the manifest")
    return package


def build_id(version):
    """The installed folder and pointer use the build id of the update manifest, not the version."""
    return build_package.update_header(COMMITS[version], CREATED_AT)["build"]


def run_launcher(command, profile, *args):
    env = dict(os.environ)
    env.update(LOCALAPPDATA=str(profile / "Local"), APPDATA=str(profile / "Roaming"), USERPROFILE=str(profile / "User"))
    return subprocess.run(
        [*command, *args], env=env, capture_output=True, text=True, timeout=TIMEOUT_SECONDS, check=False
    )


def install(command, profile, package, key):
    return run_launcher(
        command, profile, "--installer-apply", "--consent", "--package", str(package), "--public-key", str(key)
    )


def current_version(profile):
    pointer = profile / PRODUCT / "current"
    return pointer.read_text(encoding="utf-8").strip() if pointer.is_file() else None


def installed_files(profile, version):
    root = profile / PRODUCT / "versions" / version
    if not root.is_dir():
        return None
    return {path.relative_to(root).as_posix(): path.read_bytes() for path in root.rglob("*") if path.is_file()}


def rehearse(command, work):
    profile = work / "profile"
    for folder in ("Local", "Roaming", "User"):
        (profile / folder).mkdir(parents=True)
    write_tree(profile, USER_FILES)
    key = work / KEY_FILE
    key.write_text(base64.b64encode(ed25519_sign.public_key(SIGNING_SEED)).decode(), encoding="ascii")
    first, second = make_package(work, FIRST), make_package(work, SECOND)
    tampered = make_package(work, TAMPERED, tamper=True)

    result = install(command, profile, first, key)
    expect(result.returncode == 0, f"first install failed: {result.stderr.strip()}")
    expect(current_version(profile) == build_id(FIRST), "first install did not make the first version current")
    expect(installed_files(profile, build_id(FIRST)) == SOURCES[FIRST], "first version files differ from the package")
    after_install = clean_pc_check.snapshot(profile, [PRODUCT])

    result = install(command, profile, second, key)
    expect(result.returncode == 0, f"update failed: {result.stderr.strip()}")
    expect(current_version(profile) == build_id(SECOND), "update did not switch the pointer to the second version")
    expect(installed_files(profile, build_id(SECOND)) == SOURCES[SECOND], "second version files differ from the package")
    expect(installed_files(profile, build_id(FIRST)) == SOURCES[FIRST], "update changed the previous version")

    result = install(command, profile, second, key)
    expect(result.returncode == 0, f"repeating the update failed: {result.stderr.strip()}")
    expect(current_version(profile) == build_id(SECOND), "repeating the update moved the pointer")

    result = install(command, profile, tampered, key)
    expect(result.returncode != 0, "a package that does not match its manifest was installed")
    expect(current_version(profile) == build_id(SECOND), "a refused package changed the current version")
    expect(installed_files(profile, build_id(TAMPERED)) is None, "a refused package left a published version")

    problems = clean_pc_check.diff(after_install, clean_pc_check.snapshot(profile, [PRODUCT]))
    expect(not problems, "the update changed files outside the product: " + "; ".join(problems))
    for name, data in USER_FILES.items():
        expect((profile / name).read_bytes() == data, f"synthetic user file changed: {name}")
    return {"first": build_id(FIRST), "second": build_id(SECOND), "current": current_version(profile)}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--launcher", required=True)
    parser.add_argument("--launcher-arg", action="append", default=[])
    parser.add_argument("--work")
    args = parser.parse_args(argv)
    command = [args.launcher, *args.launcher_arg]
    try:
        with contextlib.ExitStack() as stack:
            if args.work:
                work = Path(args.work)
                expect(not work.exists() or not any(work.iterdir()), f"work folder is not empty: {work}")
                work.mkdir(parents=True, exist_ok=True)
            else:
                work = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="ads-update-rehearsal-")))
            summary = rehearse(command, work)
    except (RehearsalError, build_package.PackageError, OSError, subprocess.SubprocessError) as error:
        print(f"update-rehearsal: {error}", file=sys.stderr)
        return 1
    print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
