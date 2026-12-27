import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402
from workflow_testkit import (  # noqa: E402
    DEVELOP_SAVE,
    WORKFLOWS,
    bash_path,
    missing_trigger_paths,
    repository_files,
    run_bodies,
    trigger_paths,
    unwritten_rust_caches,
    workflow_files,
    workflow_jobs,
    write_grants,
)

WORKFLOW = WORKFLOWS / "package.yml"
NOT_A_RELEASE = "inputs.ref == '' && inputs.version == ''"


def steps(job):
    return re.split(r"(?m)^      - ", job)[1:]


class PackageWorkflowTest(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOW)
        self.steps = [step for job in self.jobs.values() for step in steps(job)]

    def step(self, action):
        [found] = [step for step in self.steps if f"uses: {action}@" in step]
        return found

    def test_windows_package_takes_every_program_from_the_packager(self):
        job = self.jobs["package-windows"]
        for name in build_package.WINDOWS_COMPONENTS:
            self.assertNotIn(name, job)
        for variable, option in (("bins", "--bin"), ("components", "--component")):
            line = f"${variable} = -split $env:PACKAGE_COMPONENTS | ForEach-Object {{ '{option}', $_ }}"
            self.assertEqual(re.findall(rf"(?m)^ +(\${variable} = .*)$", job), [line])
        for command, listed in (
            ("cargo build", "--workspace @bins"),
            ("build_package.py stage", "@components"),
            ("build_package.py inventory", "@components"),
        ):
            with self.subTest(command):
                self.assertRegex(job, rf"(?m)^ .*{re.escape(command)} .*{listed}$")

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_the_list_is_the_one_of_the_tree_and_never_empty(self):
        [script] = [body for body in run_bodies(self.jobs["package-windows"]) if "GITHUB_ENV" in body]
        for names in (("one", "two"), ("one",), ()):
            with self.subTest(names), tempfile.TemporaryDirectory() as folder:
                packager = Path(folder) / "tools" / "package" / "build_package.py"
                packager.parent.mkdir(parents=True)
                packager.write_text(f"WINDOWS_COMPONENTS = {names!r}\n", encoding="utf-8")
                written = Path(folder) / "env"
                written.touch()
                done = subprocess.run(
                    [bash_path(), "-c", 'python() { "$PYTHON" "$@"; }\n' + textwrap.dedent(script)],
                    cwd=folder, env={**os.environ, "PYTHON": sys.executable, "GITHUB_ENV": "env"}, capture_output=True,
                )
                self.assertEqual(done.returncode == 0, bool(names), done)
                self.assertEqual(
                    written.read_bytes().decode(), f"PACKAGE_COMPONENTS={' '.join(names)}\n" if names else ""
                )

    def test_no_build_restores_a_rust_cache(self):
        self.assertNotIn("rust-cache", self.text)

    def test_release_build_skips_the_npm_cache(self):
        step = self.step("actions/setup-node")
        self.assertIn("          cache: ${{ %s && 'npm' || '' }}\n" % NOT_A_RELEASE, step)
        self.assertIn("          package-manager-cache: ${{ %s }}\n" % NOT_A_RELEASE, step)

    def test_no_other_step_uses_a_cache(self):
        cached = [step.splitlines()[0] for step in self.steps if "cache" in step]
        self.assertEqual(len(cached), 1, cached)

    def test_reads_no_secret_and_signs_nothing(self):
        self.assertNotRegex(self.text, r"\bsecrets\b")
        self.assertNotIn("SIGNING_KEY", self.text)
        self.assertNotIn("build_package.py sign", self.text)

    def test_never_gets_a_write_permission(self):
        self.assertIn("permissions:\n  contents: read\n", self.header)
        self.assertEqual(write_grants(self.text), [])


class CleanPcWorkflowTest(unittest.TestCase):
    SCRIPT_TESTS = ("test_clean_pc_*.py", "test_update_rehearsal.py", "test_bootstrap_*.py")

    def setUp(self):
        self.text = (WORKFLOWS / "clean-pc.yml").read_text(encoding="utf-8")
        self.header, self.jobs = workflow_jobs(WORKFLOWS / "clean-pc.yml")
        self.paths = [entry for _, _, entry in trigger_paths(self.text)]

    def test_script_tests_run_apart_from_the_build(self):
        self.assertEqual(set(self.jobs), {"clean-pc", "clean-pc-scripts"})
        build, scripts = self.jobs["clean-pc"], self.jobs["clean-pc-scripts"]
        for pattern in self.SCRIPT_TESTS:
            self.assertIn(f"python -B -m unittest discover -s tools -p '{pattern}' -v", scripts)
        self.assertNotIn("unittest", build)
        self.assertIn("cargo build --locked --release", build)
        self.assertNotIn("cargo", scripts)
        self.assertIn("    runs-on: windows-latest\n", scripts)
        self.assertNotRegex(scripts, r"(?m)^    (if|needs|continue-on-error):")

    def test_restores_no_rust_cache(self):
        self.assertNotIn("rust-cache", self.text)

    def test_every_trigger_path_exists(self):
        self.assertTrue(self.paths)
        self.assertEqual(missing_trigger_paths(self.text, repository_files()), [])

    def test_packager_used_by_the_rehearsal_triggers_the_workflow(self):
        self.assertIn("tools/package/build_package.py", self.paths)


# A job whose outputs have the texts that prove `a` is true on `develop` and `reuse` is not.
OPEN_ONLY = "    if: github.event.pull_request.state != 'closed'\n"
OUTPUT_A = "${{ github.ref == 'refs/heads/develop' && github.event_name != 'pull_request' && 'true' || steps.filter.outputs.a }}"
OUTPUT_REUSE = "${{ github.event_name == 'pull_request' && steps.reuse.outputs.reuse }}"
CHANGES = f"""  changes:
{OPEN_ONLY}    outputs:
      a: {OUTPUT_A}
      reuse: {OUTPUT_REUSE}
    runs-on: ubuntu-latest
    steps:
      - run: exit 1
"""


def with_paths(block):
    return f"name: X\non:\n  pull_request:\n{block}\n  workflow_dispatch:\n\njobs:\n  a:\n    name: a\n"


class EveryWorkflowTest(unittest.TestCase):
    def test_every_trigger_path_of_every_workflow_exists(self):
        files = repository_files()
        read = {}
        for path in workflow_files():
            text = path.read_text(encoding="utf-8")
            read[path.name] = len(trigger_paths(text))
            self.assertEqual(missing_trigger_paths(text, files), [], path.name)
        self.assertGreater(read["clean-pc.yml"], 0)
        self.assertGreater(read["package.yml"], 0)

    def test_reads_every_way_to_write_an_entry(self):
        for label, block in {
            "double quotes": '    paths:\n      - "a/gone.py"\n      - "b"',
            "single quotes": "    paths:\n      - 'a/gone.py'\n      - 'b'",
            "plain": "    paths:\n      - a/gone.py\n      - b",
            "comments": "    paths: # why\n      # note\n      - a/gone.py # note\n\n      - b",
            "same indent as the key": "    paths:\n    - a/gone.py\n    - b",
            "flow": "    paths: [a/gone.py, 'b']",
            "flow in lines": '    paths: [\n      "a/gone.py",\n      b,\n    ]',
            "quoted key": '    "paths":\n      - a/gone.py\n      - b',
        }.items():
            with self.subTest(label):
                text = with_paths(block)
                self.assertEqual([entry for _, _, entry in trigger_paths(text)], ["a/gone.py", "b"])
                self.assertEqual(missing_trigger_paths(text, ["b"]), ["a/gone.py"])

    def test_reads_every_event_and_the_ignored_paths(self):
        text = with_paths("    paths:\n      - a\n  push:\n    branches: [develop]\n    paths-ignore: [b]")
        self.assertEqual(trigger_paths(text), [("pull_request", "paths", "a"), ("push", "paths-ignore", "b")])

    def test_an_input_named_paths_is_not_a_filter(self):
        inputs = "    inputs:\n      paths:\n        type: string\n        description: x"
        text = with_paths("    paths: [a]").replace("  workflow_dispatch:", f"  workflow_dispatch:\n{inputs}")
        self.assertEqual(trigger_paths(text), [("pull_request", "paths", "a")])

    def test_unreadable_entries_are_rejected(self):
        for block in (
            "    paths: *shared",
            "    paths:\n      - *shared",
            "    paths:\n      - >-\n        a",
            '    paths:\n      - "a\\x62"',
            "    paths:",
            "    paths:\n      ? a",
            "    paths:\n    - a\n    -\n      b",
        ):
            with self.subTest(block), self.assertRaises(ValueError):
                trigger_paths(with_paths(block))
        with self.assertRaises(ValueError):
            trigger_paths("on:\n  push: {paths: [a]}\njobs:\n")

    def test_globs_need_a_file_that_matches(self):
        files = ["crates/a/src/lib.rs", "docs/x.md"]
        for entry, exists in {
            "crates/**": True,
            "crates/*": False,
            "**/*.md": True,
            "docs/*.md": True,
            "!docs/x.md": True,
            "docs/[xy].md": True,
            "crates/b/**": False,
            "docs/xxmd": False,
        }.items():
            with self.subTest(entry):
                missing = missing_trigger_paths(with_paths(f"    paths:\n      - '{entry}'"), files)
                self.assertEqual(missing, [] if exists else [entry])

    def test_every_restored_rust_cache_is_written_on_develop(self):
        self.assertIn("Swatinem/rust-cache@", (WORKFLOWS / "ci.yml").read_text(encoding="utf-8"))
        self.assertEqual(unwritten_rust_caches(workflow_files()), [])

    def test_a_rust_cache_nobody_writes_is_found(self):
        def job(name, save, runner="ubuntu-latest", key="shared-key: k", extra="", step=""):
            save = f"          save-if: {save}\n" if save else ""
            return (
                f"  {name}:\n{extra}    runs-on: {runner}\n    steps:\n      - name: Cache\n{step}"
                f"        uses: Swatinem/rust-cache@abc # v2\n        with:\n          {key}\n{save}"
            )

        push = "on:\n  push:\n    branches: [develop]\n"
        selected = "    needs: changes\n    if: needs.changes.outputs.a == 'true'\n"

        def after_changes(extra, needed=CHANGES):
            return (push, needed + job("w", None, extra=extra))

        reader = ("reader.yml", "on:\n  pull_request:\n", job("r", "false"))
        for label, writer, found in (
            ("no writer", (push, job("w", "false")), 2),
            ("saves on develop", (push, job("w", DEVELOP_SAVE)), 0),
            ("saves by default", (push, job("w", None)), 0),
            ("branches in lines", ("on:\n  push:\n    branches:\n      - 'develop'\n", job("w", None)), 0),
            ("schedule", ("on:\n  schedule:\n    - cron: '1 1 * * 1'\n", job("w", None)), 0),
            ("never on develop", ("on:\n  pull_request:\n", job("w", None)), 2),
            ("other branch", ("on:\n  push:\n    branches: [main]\n", job("w", None)), 2),
            ("develop ignored", ("on:\n  push:\n    branches-ignore: [develop]\n", job("w", None)), 2),
            ("other branch ignored", ("on:\n  push:\n    branches-ignore: ['docs/**']\n", job("w", None)), 0),
            ("every branch", ("on:\n  push:\n    branches: ['**']\n", job("w", None)), 0),
            ("develop taken out", ("on:\n  push:\n    branches: ['**', '!develop']\n", job("w", None)), 2),
            ("only tags", ("on:\n  push:\n    tags: ['v*']\n", job("w", None)), 2),
            ("ignore list with an exception", ("on:\n  push:\n    branches-ignore: ['x', '!y']\n", job("w", None)), 2),
            ("ignored in one line", ("on:\n  push: {branches-ignore: [develop]}\n", job("w", None)), 2),
            ("quoted ignore key", ('on:\n  push:\n    "branches-ignore": [develop]\n', job("w", None)), 2),
            ("alias of a list", ("on:\n  push:\n    branches: *shared\n", job("w", None)), 2),
            ("only some paths", (f"{push}    paths: ['docs/**']\n", job("w", None)), 2),
            ("not some paths", (f"{push}    paths-ignore: ['docs/**']\n", job("w", None)), 2),
            ("push outside the triggers", ("on:\n  pull_request:\nenv:\n  push:\n", job("w", None)), 2),
            ("job of pull requests", (push, job("w", None, extra="    if: github.event_name == 'pull_request'\n")), 2),
            ("job condition in lines", (push, job("w", None, extra="    if: >-\n      false\n")), 2),
            ("job condition below the key", (push, job("w", None, extra="    if:\n      false\n")), 2),
            ("step with a condition", (push, job("w", None, step="        if: github.event_name == 'pull_request'\n")), 2),
            ("open pull request or push", (push, job("w", None, extra=OPEN_ONLY)), 0),
            ("output of the filter", after_changes(selected), 0),
            ("no reuse", after_changes(selected.replace("a == 'true'", "reuse != 'true'")), 0),
            ("output nobody writes", after_changes(selected.replace("outputs.a", "outputs.b")), 2),
            ("output without the job", after_changes(selected.replace("    needs: changes\n", "")), 2),
            ("needs a job that is skipped", after_changes(selected, CHANGES.replace("state !=", "state ==")), 2),
            ("needs a job that does not exist", (push, job("w", None, extra="    needs: [gone]\n")), 2),
            ("other system", (push, job("w", None, runner="windows-latest")), 1),
            ("other key", (push, job("w", None, key="shared-key: z")), 1),
        ):
            with self.subTest(label), tempfile.TemporaryDirectory() as folder:
                paths = []
                for name, header, body in (reader, ("writer.yml", *writer)):
                    paths.append(Path(folder) / name)
                    paths[-1].write_text(f"{header}\n\njobs:\n{body}", encoding="utf-8")
                self.assertEqual(len(unwritten_rust_caches(paths)), found)

    def unwritten(self, *workflows):
        with tempfile.TemporaryDirectory() as folder:
            paths = []
            for at, text in enumerate(workflows):
                paths.append(Path(folder) / f"{at}.yml")
                paths[-1].write_text(text, encoding="utf-8")
            return unwritten_rust_caches(paths)

    def test_an_output_is_proof_only_with_the_exact_text(self):
        def found(old="", new="", condition="a == 'true'"):
            self.assertIn(old, CHANGES)
            return len(self.unwritten(
                f"on:\n  push:\n    branches: [develop]\n\njobs:\n{CHANGES.replace(old, new) if old else CHANGES}"
                f"  w:\n    needs: changes\n    if: needs.changes.outputs.{condition}\n    runs-on: ubuntu-latest\n"
                "    steps:\n      - uses: Swatinem/rust-cache@abc\n        with:\n          shared-key: k\n"
            ))

        not_reused = "reuse != 'true'"
        self.assertEqual(found(), 0)
        self.assertEqual(found(condition=not_reused), 0)
        for label, answer in {
            "another name": found("outputs.a }}", "outputs.b }}"),
            "another key": found("      a: ", "      b: "),
            "another step": found("steps.filter", "steps.other"),
            "fixed text": found(OUTPUT_A, "'true'"),
            "value in lines": found(OUTPUT_A, f">-\n        {OUTPUT_A}"),
            "no outputs": found("    outputs:\n", "    other:\n"),
            "outputs in one line": found("    outputs:\n", "    outputs: {a: x}\n"),
            "opposite condition": found(condition="a != 'true'"),
            "reuse with the text of the filter": found(OUTPUT_REUSE, OUTPUT_A.replace(".a }}", ".reuse }}"), not_reused),
            "output with the text of reuse": found(OUTPUT_A, OUTPUT_REUSE),
            "opposite condition of reuse": found(condition="reuse == 'true'"),
        }.items():
            with self.subTest(label):
                self.assertEqual(answer, 1)

    def test_each_output_of_the_ci_that_saves_a_cache_is_proven(self):
        text = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")
        saved = {}
        for job in workflow_jobs(WORKFLOWS / "ci.yml")[1].values():
            if f"save-if: {DEVELOP_SAVE}\n" in job:
                [name] = re.findall(r"(?m)^    if: needs\.changes\.outputs\.(\w+) [!=]= 'true'$", job)
                saved[name] = re.search(r"(?m)^          shared-key: (.+)$", job)[1]
        self.assertLessEqual({"reuse", "shell", "pty", "vault", "launcher"}, set(saved))
        self.assertEqual(self.unwritten(text), [])
        for name, key in saved.items():
            [line] = re.findall(rf"(?m)^      {name}: .*$", text)
            step = "reuse" if name == "reuse" else "filter"
            for label, other in {
                "changed letter": line.replace("github.event_name", "github.event_nama"),
                "another name": line.replace(f"outputs.{name} ", "outputs.ui "),
                "answer of the step": f"      {name}: ${{{{ steps.{step}.outputs.{name} }}}}",
            }.items():
                with self.subTest(name, change=label):
                    self.assertNotEqual(other, line)
                    self.assertEqual({cache for _, _, cache in self.unwritten(text.replace(line, other))}, {key})

    def test_the_name_of_a_cache_is_the_one_the_action_uses(self):
        def job(name, key, save):
            return (
                f"  {name}:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: Swatinem/rust-cache@abc\n"
                f"        with:\n          {key}\n          save-if: {save}\n"
            )

        for name, own, shared, same in (
            ("build", "key: ci", "build/ci", False),
            ("build", "key: ci", "ci-build", True),
            ("build", "key: ''", "build", True),
            ("build", "key: ''", "build/", False),
            ("build", "key: 'ci '", "ci-build", True),
            ("build", "key: ' '", "build", True),
            ("build", "key: ci", "' ci-build '", True),
        ):
            with self.subTest(own, shared=shared):
                found = self.unwritten(
                    f"on:\n  pull_request:\n\njobs:\n{job(name, own, 'false')}",
                    f"on:\n  push:\n    branches: [develop]\n\njobs:\n{job('w', f'shared-key: {shared}', 'true')}",
                )
                self.assertEqual([(file, reader) for file, reader, _ in found], [] if same else [("0.yml", name)])

    def test_each_part_of_the_key_separates_the_caches(self):
        def workflow(trigger, save, env="", job="", step="", action="Swatinem/rust-cache@abc", runner="ubuntu-latest",
                     key="shared-key: k"):
            return (
                f"on:\n{trigger}{env}\njobs:\n  j:\n{job}    runs-on: {runner}\n    steps:\n      - uses: {action}\n"
                f"{step}        with:\n          {key}\n          save-if: {save}\n"
            )

        def found(reader, writer):
            return len(self.unwritten(
                workflow("  pull_request:\n", "false", **reader),
                workflow("  push:\n    branches: [develop]\n", "true", **writer),
            ))

        flags = {
            "env": "env:\n  RUSTFLAGS: -D warnings\n",
            "job": "    env:\n      RUSTFLAGS: '-D warnings'\n",
            "step": '        env:\n          RUSTFLAGS: "-D warnings"\n',
        }
        for label, part in {
            "runner": {"runner": "windows-latest"},
            "action": {"action": "Swatinem/rust-cache@abd"},
            "shared key": {"key": "shared-key: z"},
            "own key": {"key": "key: k"},
            "workspaces": {"key": "shared-key: k\n          workspaces: a"},
            **{f"variable of the {level}": {level: text} for level, text in flags.items()},
            "compiler variable": {"job": "    env:\n      CC_x86_64: clang\n"},
        }.items():
            with self.subTest(label):
                self.assertEqual(found(part, part), 0)
                self.assertEqual(found(part, {}), 1)
                self.assertEqual(found({}, part), 1)
        for part in flags:
            for other in flags:
                with self.subTest(part=part, other=other):
                    self.assertEqual(found({part: flags[part]}, {other: flags[other]}), 0)
        # Neither changes the key.
        self.assertEqual(found({"job": "    env:\n      OTHER: a\n      RUSTFLAGS: ''\n"}, {}), 0)
        self.assertEqual(found({"key": "shared-key: k\n          workspaces: ."}, {}), 0)

    def test_a_part_of_the_key_it_cannot_read_is_refused(self):
        def workflow(job="", runner=" ubuntu-latest", inputs="shared-key: k"):
            return (
                f"on:\n  push:\n\njobs:\n  j:\n{job}    runs-on:{runner}\n    steps:\n      - uses: Swatinem/rust-cache@abc\n"
                f"        with:\n          {inputs}\n"
            )

        self.assertEqual(self.unwritten(workflow()), [])
        for label, parts in {
            "runner of a matrix": {"runner": " ${{ matrix.os }}"},
            "runner in lines": {"runner": "\n      - self-hosted"},
            "container": {"job": "    container: rust:1\n"},
            "key of a matrix": {"inputs": "shared-key: ${{ matrix.os }}"},
            "variable of a matrix": {"job": "    env:\n      RUSTFLAGS: ${{ matrix.flags }}\n"},
            "variable in lines": {"job": "    env:\n      RUSTFLAGS: >-\n        -D warnings\n"},
            "variables in one line": {"job": "    env: {RUSTFLAGS: a}\n"},
            **{name: {"inputs": f"shared-key: k\n          {name}: x"} for name in (
                "prefix-key", "env-vars", "add-job-id-key", "add-rust-environment-hash-key", "cmd-format")},
        }.items():
            with self.subTest(label), self.assertRaises(ValueError):
                self.unwritten(workflow(**parts))

    def cache_step(self, step):
        """What the check answers for a single step, in a job that surely runs on `develop`."""
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "one.yml"
            path.write_text(
                "on:\n  push:\n    branches: [develop]\n\njobs:\n  one:\n    runs-on: ubuntu-latest\n    steps:\n" + step,
                encoding="utf-8",
            )
            return unwritten_rust_caches([path])

    def test_a_list_inside_a_rust_cache_step_does_not_end_it(self):
        for dash in ("      - ", "    - "):
            inner = " " * len(dash)
            step = (
                f"{dash}uses: Swatinem/rust-cache@abc\n{inner}with:\n{inner}  shared-key: k\n"
                f"{inner}  workspaces: |\n{inner}    - a\n{inner}    - b\n{inner}  save-if: %s\n{dash}run: x\n"
            )
            with self.subTest(dash):
                self.assertEqual(self.cache_step(step % "false"), [("one.yml", "one", "k")])
                self.assertEqual(self.cache_step(step % "true"), [])

    def test_the_name_of_the_action_in_a_command_is_not_a_cache(self):
        for step in (
            '      - run: echo "Swatinem/rust-cache@abc"\n',
            "      - name: Swatinem/rust-cache@abc\n        run: |\n          uses: Swatinem/rust-cache@abc\n",
            "      - uses: other/action@abc\n        with:\n          text: Swatinem/rust-cache@abc\n",
        ):
            with self.subTest(step):
                self.assertEqual(self.cache_step(step), [])

    def test_a_rust_cache_in_any_case_is_found(self):
        for action in ("swatinem/rust-cache", "SWATINEM/Rust-Cache"):
            with self.subTest(action):
                step = f"      - uses: {action}@abc\n        with:\n          shared-key: k\n          save-if: false\n"
                self.assertEqual(self.cache_step(step), [("one.yml", "one", "k")])

    def test_a_rust_cache_step_it_cannot_read_is_refused(self):
        uses = "      - uses: Swatinem/rust-cache@abc\n"
        for label, step in {
            "inputs in one line": f"{uses}        with: {{shared-key: k, save-if: false}}\n",
            "alias of the inputs": f"{uses}        with: *shared\n",
            "alias of a step": "      - run: x\n      - *cache\n",
            "alias of an action": "      - uses: *cache\n",
            "step in one line": "      - {uses: Swatinem/rust-cache@abc, with: {save-if: false}}\n",
            "dash alone in its line": "      - run: x\n      -\n        uses: Swatinem/rust-cache@abc\n",
            "action in lines": "      - uses: >-\n          Swatinem/rust-cache@abc\n",
            "action below the key": "      - uses:\n          Swatinem/rust-cache@abc\n",
            "neither an action nor a command": "      - name: x\n",
            "never saves": f"{uses}        with:\n          shared-key: k\n          lookup-only: true\n",
            "other input": f"{uses}        with:\n          prefix-key: k\n",
            "value in lines": f"{uses}        with:\n          save-if: >-\n            false\n",
            "value below the key": f"{uses}        with:\n          save-if:\n            false\n",
            "plain value that goes on": f"{uses}        with:\n          shared-key: k\n            z\n",
        }.items():
            with self.subTest(label), self.assertRaises(ValueError):
                self.cache_step(step)


if __name__ == "__main__":
    unittest.main()
