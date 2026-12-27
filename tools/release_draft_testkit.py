"""Draft release tests: the fixture values they share and the runner for the workflow's steps."""

import os
import subprocess
import sys
import tempfile
import textwrap
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_testkit import WORKFLOWS, bash_path, run_bodies, workflow_jobs  # noqa: E402


WORKFLOW = WORKFLOWS / "release-draft.yml"
SHA = "0123456789abcdef0123456789abcdef01234567"
REPO = "example/project"
VERSION = "0.1.0-rc.1"
ARCHIVE, MANIFEST, SIGNATURE = (f"ads-{VERSION}{suffix}" for suffix in (".zip", ".update.json", ".update.json.sig"))
ASSET_NAME = r"^[A-Za-z0-9][A-Za-z0-9._-]*$"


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
