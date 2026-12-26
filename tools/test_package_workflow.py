import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent / "package"))
import build_package  # noqa: E402
from workflow_testkit import (  # noqa: E402
    DEVELOP_SAVE,
    ROOT,
    WORKFLOWS,
    bash_path,
    missing_trigger_paths,
    repository_files,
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

    def test_windows_package_builds_and_stages_every_component(self):
        job = self.jobs["package-windows"]
        [build] = re.findall(r"cargo build .*--bins", job)
        [listed] = re.findall(r"\$components = @\(([^)]*)\)", job)
        self.assertEqual(tuple(re.findall(r"'(ads-[a-z-]+)'", listed)), build_package.WINDOWS_COMPONENTS)
        built = re.findall(r"-p (\S+)", build)
        for name in build_package.WINDOWS_COMPONENTS:
            # A program under src/bin belongs to the crate around it; the others name their crate.
            sources = list(ROOT.glob(f"crates/**/src/bin/{name}.rs"))
            crate = name
            if sources:
                manifest = (sources[0].parents[2] / "Cargo.toml").read_text(encoding="utf-8")
                crate = re.search(r'(?m)^name = "([^"]+)"', manifest)[1]
            self.assertIn(crate, built, name)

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
    SCRIPT_TESTS = ("test_clean_pc_*.py", "test_update_rehearsal.py", "test_bootstrap.py")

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


# A job that decides as `changes` does: `a` is always chosen on `develop`, and `reuse` never is.
OPEN_ONLY = "    if: github.event.pull_request.state != 'closed'\n"
CHANGES = f"""  changes:
{OPEN_ONLY}    outputs:
      a: ${{{{ steps.filter.outputs.a }}}}
      reuse: ${{{{ steps.reuse.outputs.reuse }}}}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@abc
      - id: reuse
        env:
          EDIT: ${{{{ github.event.action == 'edited' && !github.event.changes.base }}}}
        run: echo "reuse=$EDIT" >> "$GITHUB_OUTPUT"
      - name: Filter
        id: filter
        if: steps.reuse.outputs.reuse != 'true'
        env:
          EVENT: ${{{{ github.event_name }}}}
          REF: ${{{{ github.ref }}}}
        run: |
          a=true
          if [ "$EVENT" != push ] || [ "$REF" != refs/heads/develop ]; then
            a=$(git diff --name-only)
          fi
          echo "a=$a" >> "$GITHUB_OUTPUT"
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

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_every_restored_rust_cache_is_written_on_develop(self):
        self.assertIn("Swatinem/rust-cache@", (WORKFLOWS / "ci.yml").read_text(encoding="utf-8"))
        self.assertEqual(unwritten_rust_caches(workflow_files()), [])

    @unittest.skipUnless(bash_path(), "requires bash")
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
            ("needs a job that is skipped", after_changes(selected, CHANGES.replace("!=", "==")), 2),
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

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_an_output_is_proof_only_with_the_value_it_has_on_develop(self):
        def found(changes=CHANGES, condition="a == 'true'", triggers="  push:\n    branches: [develop]\n"):
            return len(self.unwritten(
                f"on:\n{triggers}\njobs:\n{changes}"
                f"  w:\n    needs: changes\n    if: needs.changes.outputs.{condition}\n    runs-on: ubuntu-latest\n"
                "    steps:\n      - uses: Swatinem/rust-cache@abc\n        with:\n          shared-key: k\n"
            ))

        def changed(old, new):
            self.assertEqual(CHANGES.count(old), 1, old)
            return CHANGES.replace(old, new)

        published = "      a: ${{ steps.filter.outputs.a }}\n"
        self.assertEqual(found(), 0)
        self.assertEqual(found(condition="reuse != 'true'"), 0)
        # A new output counts as soon as its step gives it the value.
        new = changed(published, f"{published}      b: ${{{{ steps.filter.outputs.b }}}}\n")
        self.assertEqual(found(new, "b == 'true'"), 1)
        writes = new.replace('          echo "a=$a"', '          echo "b=true" >> "$GITHUB_OUTPUT"\n          echo "a=$a"')
        self.assertEqual(found(writes, "b == 'true'"), 0)
        self.assertEqual(found(writes.replace("b=true", "b=false"), "b == 'true'"), 1)
        schedule = "  schedule:\n    - cron: '1 1 * * 1'\n"
        for label, answer in {
            "always false": found(changed("          a=true\n", "          a=false\n")),
            "fixed text": found(changed(published, "      a: x\n")),
            "fixed false": found(changed(published, "      a: 'false'\n")),
            "unknown expression": found(changed(published, "      a: ${{ vars.A }}\n")),
            "step that does not exist": found(changed(published, "      a: ${{ steps.gone.outputs.a }}\n")),
            "step of an action": found(changed("      - name: Filter\n        id: filter\n", "      - id: x\n").replace(
                "actions/checkout@abc\n", "actions/checkout@abc\n        id: filter\n")),
            "skipped step": found(changed("reuse != 'true'\n", "reuse == 'true'\n")),
            "unknown step condition": found(changed("if: steps.reuse.outputs.reuse != 'true'", "if: vars.A == 'true'")),
            "unknown environment": found(changed("${{ github.ref }}", "${{ vars.REF }}")),
            "step that fails": found(changed("          a=true\n", "          a=true\n          false\n")),
            "step that may fail": found(changed("        id: filter\n", "        id: filter\n        continue-on-error: true\n")),
            "answer taken from the files": found(changed('"$REF" !=', '"$REF" =')),
            "reuse always true": found(changed("reuse=$EDIT", "reuse=true"), "reuse != 'true'"),
            "reuse in another case": found(changed("reuse=$EDIT", "reuse=TRUE"), "reuse != 'true'"),
            "value of a push in a schedule": found(triggers=schedule),
        }.items():
            with self.subTest(label):
                self.assertEqual(answer, 1)
        self.assertEqual(found(changed('"$EVENT" != push', '"$EVENT" != schedule'), triggers=schedule), 0)

    def deciding(self, test, name="Filter"):
        """The job `changes` with an output `a` that is true on `develop` only when the shell test holds."""
        changes = CHANGES.replace("          a=true\n", f"          if {test}; then a=true; else a=false; fi\n")
        self.assertNotEqual(changes, CHANGES)
        return changes.replace("- name: Filter\n", f"- name: {name}\n")

    def after_changes(self, changes, header="", key="k", footer=""):
        """A workflow whose only Rust cache is saved by a job that waits for the output `a`."""
        return (
            f"on:\n  push:\n    branches: [develop]\n{header}\njobs:\n{changes}"
            "  w:\n    needs: changes\n    if: needs.changes.outputs.a == 'true'\n    runs-on: ubuntu-latest\n"
            f"    steps:\n      - uses: Swatinem/rust-cache@abc\n        with:\n          shared-key: {key}\n{footer}"
        )

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_a_workflow_environment_leaves_the_outputs_unknown(self):
        changes = self.deciding('[ "$MODE" != develop ]')
        self.assertEqual(self.unwritten(self.after_changes(changes)), [])
        for env in ("env:\n  MODE: develop\n", '"env":\n  MODE: develop\n'):
            with self.subTest(env):
                self.assertEqual(self.unwritten(self.after_changes(changes, env)), [("0.yml", "w", "k")])

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_workflow_defaults_leave_the_outputs_unknown(self):
        for default, test in (("shell: sh", '[ -n "$BASH_VERSION" ]'), ("working-directory: docs", "[ -d .github ]")):
            with self.subTest(default):
                changes = self.deciding(test)
                self.assertEqual(self.unwritten(self.after_changes(changes)), [])
                header = f"defaults:\n  run:\n    {default}\n"
                self.assertEqual(self.unwritten(self.after_changes(changes, header)), [("0.yml", "w", "k")])

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_workflow_keys_after_the_jobs_belong_to_the_header(self):
        changes = self.deciding('[ "$MODE" != develop ] && [ -n "$BASH_VERSION" ]')
        self.assertEqual(self.unwritten(self.after_changes(changes)), [])
        for footer in ("env:\n  MODE: develop\n", "\n# note\ndefaults:\n  run:\n    shell: sh\n"):
            with self.subTest(footer):
                self.assertEqual(self.unwritten(self.after_changes(changes, footer=footer)), [("0.yml", "w", "k")])

    @unittest.skipUnless(bash_path(), "requires bash")
    def test_the_same_job_under_another_header_has_its_own_answer(self):
        for name, headers in {
            "plain first": ("", "env:\n  MODE: develop\n"),
            "environment first": ("env:\n  MODE: develop\n", ""),
        }.items():
            with self.subTest(name):
                # The name makes a job that no other test has run.
                changes = self.deciding('[ "$MODE" != develop ]', name)
                workflows = [self.after_changes(changes, header, f"k{at}") for at, header in enumerate(headers)]
                at = headers.index("env:\n  MODE: develop\n")
                self.assertEqual(self.unwritten(*workflows), [(f"{at}.yml", "w", f"k{at}")])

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
