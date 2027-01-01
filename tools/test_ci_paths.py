"""Keep Windows path filters in sync with workspace dependencies."""

import re
import shlex
import textwrap
import unittest

from check_deps import ROOT, load_metadata, relative_dir
from workflow_testkit import DEVELOP_SAVE, WORKFLOWS, workflow_jobs

CI = WORKFLOWS / "ci.yml"


WINDOWS_MODULE = re.compile(r"(?:^|/)(?:win|windows)(?:\.rs$|/)")
UNSAFE_CODE = re.compile(r"\bunsafe\s*(?:\{|fn\b|impl\b|extern\b)")
RUN_KEY = re.compile(r"^( *)(- )?run:(?: +(.*))?$")
ASSIGNMENT = re.compile(r"^[A-Za-z_]\w*=")
SHELL_TOKEN = re.compile(
    r"(?P<separator>\n|[;&|]+)|[ \t]+|\\\n|#[^\n]*|"
    r"""(?P<word>(?:\\[\s\S]|'[^'\n]*'|"(?:\\[^\n]|[^"\\\n])*"|[^ \t\n;&|<>()'"\\\x60])+)""",
)


def windows_unsafe_crates(packages, metadata):
    """Workspace crates with a Windows module (`win.rs`, `windows.rs` or such a folder) that uses `unsafe`."""
    found = set()
    for name, package in packages.items():
        folder = ROOT / relative_dir(package["manifest_path"], metadata["workspace_root"])
        for source in folder.rglob("*.rs"):
            module = source.relative_to(folder).as_posix()
            if WINDOWS_MODULE.search(module) and UNSAFE_CODE.search(source.read_text(encoding="utf-8")):
                found.add(name)
                break
    return found


def windows_jobs(jobs):
    """The text of each of the `jobs` of a workflow that runs on Windows."""
    return [job for job in jobs.values() if re.search(r"(?m)^    runs-on: windows-latest$", job)]


def run_commands(job):
    """Read plain and block run scalars from conventional Windows job steps."""
    lines = job.splitlines()
    at = 0
    while at < len(lines):
        key = RUN_KEY.match(lines[at])
        at += 1
        if not key or not key[3]:
            continue
        value = key[3].strip()
        block = re.fullmatch(r"([|>])[-+]?(?:\s+#.*)?", value)
        indent = len(key[1]) + len(key[2] or "")
        body = []
        while at < len(lines):
            line = lines[at]
            width = len(line) - len(line.lstrip(" "))
            if line.strip() and width <= indent:
                break
            body.append(line)
            at += 1
        if not block:
            if value.startswith(("|", ">", "'", '"', "*", "&", "!", "{", "[", "%", "@", "`")):
                raise ValueError(f"unsupported YAML run scalar: {value}")
            if any(line.strip() and not line.lstrip().startswith("#") for line in body):
                raise ValueError("unsupported YAML run scalar: multiline plain text")
            yield from simple_commands(re.split(r"\s+#", value, maxsplit=1)[0])
            continue

        body = textwrap.dedent("\n".join(body)).split("\n")
        if block[1] == ">":
            if any(line.startswith((" ", "\t")) for line in body):
                raise ValueError("unsupported YAML run scalar: indented content in folded block")
            # Each empty line in a folded block preserves one line break.
            script = re.sub(
                r"\n+", lambda breaks: " " if len(breaks[0]) == 1 else breaks[0][1:],
                "\n".join(body).strip("\n"),
            )
            yield from simple_commands(script)
        else:
            yield from simple_commands("\n".join(body))


def simple_commands(script):
    """Tokenize simple shell commands before removing their quotes."""
    command = []
    at = 0
    while at < len(script):
        token = SHELL_TOKEN.match(script, at)
        if not token:
            raise ValueError(f"unsupported shell syntax in YAML run: {script[at:]!r}")
        at = token.end()
        if token.lastgroup == "separator":
            if command:
                yield command
                command = []
        elif token.lastgroup == "word":
            command.extend(shlex.split(token[0].replace("\\\n", ""), comments=False))
    if command:
        yield command


def cargo_commands(job):
    """`(subcommand, packages)` of each Cargo command `job` executes: `cargo` has to be the
    program, after any `NAME=value` assignments, never an argument of another one."""
    found = []
    for words in run_commands(job):
        while words and ASSIGNMENT.match(words[0]):
            words = words[1:]
        if not words or words[0] != "cargo":
            continue
        args = words[1:]
        if args and args[0].startswith("+"):
            args = args[1:]
        if not args or not re.fullmatch(r"\w+", args[0]):
            continue
        if "--" in args:
            args = args[: args.index("--")]
        packages = {args[i + 1] for i in range(1, len(args) - 1) if args[i] == "-p"}
        found.append((args[0], packages))
    return found


def status_line_command_is_valid(job):
    """Require an executable cargo test for the status-line configured-command target."""
    for words in run_commands(job):
        while words and ASSIGNMENT.match(words[0]):
            words = words[1:]
        if not words or words[0] != "cargo":
            continue
        args = words[1:]
        if args and args[0].startswith("+"):
            args = args[1:]
        if not args:
            continue
        packages = {args[i + 1] for i in range(1, len(args) - 1) if args[i] == "-p"}
        targets = {args[i + 1] for i in range(len(args) - 1) if args[i] == "--test"}
        if "ads-adapter-collectors" in packages and "configured_command" in targets:
            return args[0] == "test" and "--no-run" not in args
    return False


def missing_windows_cargo(jobs, crates):
    """`(crate, command)` pairs of `crates` that no Windows job lints (`clippy`) or tests (`test`)."""
    found = {
        (name, command)
        for job in windows_jobs(jobs)
        for command, names in cargo_commands(job)
        for name in names
    }
    return sorted((crate, command) for crate in crates for command in ("clippy", "test") if (crate, command) not in found)


def job_named(jobs, name):
    return next(job for job in windows_jobs(jobs) if re.search(rf"(?m)^    name: {re.escape(name)}$", job))


class WindowsJobSearchTest(unittest.TestCase):
    def test_a_windows_job_that_ends_with_its_runner_is_found(self):
        job = "    name: a\n    runs-on: windows-latest"
        self.assertEqual(windows_jobs({"a": job, "b": "    runs-on: ubuntu-latest"}), [job])

    def test_a_windows_job_that_ends_with_its_name_is_found(self):
        job = "    runs-on: windows-latest\n    name: a"
        self.assertEqual(job_named({"b": f"{job}-b", "a": job}, "a"), job)


class WindowsJobLayoutTest(unittest.TestCase):
    def setUp(self):
        _, self.jobs = workflow_jobs(CI)

    def test_status_line_build_step_is_refused(self):
        job = """    steps:
      - run: cargo build --locked -p ads-adapter-collectors --test configured_command -j 2
        """
        self.assertFalse(status_line_command_is_valid(job))

    def test_status_line_no_run_step_is_refused(self):
        job = """    steps:
      - run: cargo test --locked -p ads-adapter-collectors --test configured_command --no-run -j 2
        """
        self.assertFalse(status_line_command_is_valid(job))

    def test_open_parameter_tests_run_in_the_vault_job(self):
        moved = {"ads-core", "ads-child-env", "ads-adapter-claude", "ads-adapter-codex", "ads-adapter-antigravity", "ads-adapter-qwen"}
        tested = {
            job: set().union(*(names for command, names in cargo_commands(job_named(self.jobs, job)) if command == "test"))
            for job in ("vault-windows", "pty-windows")
        }
        self.assertLessEqual(moved, tested["vault-windows"])
        self.assertFalse(moved & tested["pty-windows"])

    def test_the_status_line_command_is_tested_on_windows(self):
        self.assertTrue(status_line_command_is_valid(job_named(self.jobs, "vault-windows")))

    def test_small_jobs_share_one_cache_saved_by_one_job(self):
        savers, settings = [], set()
        for name in ("fs-windows", "storage-windows", "vault-windows"):
            job = job_named(self.jobs, name)
            self.assertIn("          shared-key: windows-small\n", job, name)
            save = re.search(r"^          save-if: (.+)$", job, re.M)[1]
            if save != "false":
                self.assertEqual(save, DEVELOP_SAVE, name)
                savers.append(name)
            # A chave do cache inclui as variáveis CARGO_*: valores diferentes separariam os caches.
            settings.add(re.search(r"^    env:\n((?:      .+\n)+)", job, re.M)[1])
        self.assertEqual(savers, ["vault-windows"])
        self.assertEqual(len(settings), 1, settings)
        self.assertEqual("\n".join(self.jobs.values()).count("shared-key: windows-small\n"), 3)

    def test_windows_only_tool_tests_run_in_the_launcher_job(self):
        commands = [" ".join(words) for words in run_commands(job_named(self.jobs, "launcher-windows"))]
        self.assertIn("python -B -m unittest discover -s tools -p test_check_script.py -v", commands)

    def test_terminal_host_and_daemon_tests_share_one_build(self):
        commands = cargo_commands(job_named(self.jobs, "pty-windows"))
        crates = {"ads-ptyhost", "ads-testkit", "ads-daemon"}
        self.assertEqual(commands, [("clippy", crates), ("test", crates)])

    def test_web_terminal_starter_test_runs_where_the_interface_is_installed(self):
        job = job_named(self.jobs, "shell-check")
        self.assertIn("tools/test-start-web-terminal.ps1", job.replace("\\", "/"))
        self.assertLess(job.index("npm ci"), job.index("test-start-web-terminal.ps1"))


class WindowsPathFiltersTest(unittest.TestCase):
    def test_windows_unsafe_detection_sees_the_known_modules(self):
        metadata = load_metadata()
        packages = {pkg["name"]: pkg for pkg in metadata["packages"]}
        crates = windows_unsafe_crates(packages, metadata)
        self.assertLessEqual({"ads-private-dir", "ads-adapter-fs", "ads-adapter-vault", "ads-ptyhost"}, crates)
        self.assertNotIn("ads-core", crates)
        for module in ("src/platform/win.rs", "src/sys/windows.rs", "src/windows/handle.rs"):
            self.assertTrue(WINDOWS_MODULE.search(module), module)
        for module in ("src/window.rs", "src/winget.rs", "src/darwin.rs"):
            self.assertFalse(WINDOWS_MODULE.search(module), module)

    def test_only_executed_commands_count(self):
        _, jobs = workflow_jobs(CI)
        crates = {"ads-launcher", "ads-private-dir"}
        self.assertEqual(missing_windows_cargo(jobs, crates), [])
        active = "-p ads-launcher -p ads-private-dir"
        self.assertEqual("\n".join(jobs.values()).count(active), 2)
        steps = "\n".join(
            [
                "      # - run: cargo clippy --locked -p ads-private-dir --all-targets -- -D warnings",
                "      - name: Comentados",
                "        run: echo ok # cargo test --locked -p ads-private-dir",
                "      - run: |",
                "          # cargo clippy --locked -p ads-private-dir --all-targets",
                "          echo ok  # cargo test --locked -p ads-private-dir",
                "",
            ]
        )
        anchor = "        run: cargo test --locked -p ads-launcher -j 2\n"
        mutated = {name: job.replace(active, "-p ads-launcher") for name, job in jobs.items()}
        self.assertEqual("\n".join(mutated.values()).count(anchor), 1)
        mutated = {name: job.replace(anchor, anchor + steps) for name, job in mutated.items()}
        self.assertEqual(
            missing_windows_cargo(mutated, crates),
            [("ads-private-dir", "clippy"), ("ads-private-dir", "test")],
        )
        job = "\n".join(
            [
                "    steps:",
                "      - run: |",
                "          cargo test --locked \\",
                "            -p ads-private-dir",
                "          echo done && cargo clippy -p ads-launcher # -p ads-private-dir",
            ]
        )
        self.assertEqual(
            cargo_commands(job),
            [("test", {"ads-private-dir"}), ("clippy", {"ads-launcher"})],
        )
        printed = "\n".join(
            [
                "    steps:",
                "      - run: echo cargo test -p ads-private-dir",
                "      - run: |",
                "          echo cargo clippy -p ads-private-dir",
                '          echo "done; cargo test -p ads-private-dir"',
                "          printf '%s' 'x && cargo clippy -p ads-private-dir'",
                "          CARGO_TERM_COLOR=always cargo test -p ads-launcher | tee out.txt",
                "          cargo test -p ads-launcher -- -p ads-private-dir",
            ]
        )
        self.assertEqual(
            cargo_commands(printed),
            [("test", {"ads-launcher"}), ("test", {"ads-launcher"})],
        )

    def test_folded_run_is_one_command(self):
        job = """    steps:
      - run: >-
          cargo test --locked
          -p ads-private-dir

          cargo clippy -p ads-launcher
        """
        self.assertEqual(
            cargo_commands(job), [("test", {"ads-private-dir"}), ("clippy", {"ads-launcher"})]
        )

    def test_shell_quotes_survive_comments_and_operators(self):
        job = """    steps:
      - run: |
          echo "label # text" && cargo test -p ads-private-dir # -p ignored
          echo "&&" cargo clippy -p ignored
          cargo test -p ads-launcher \\
          # -p ignored
        """
        self.assertEqual(
            cargo_commands(job), [("test", {"ads-private-dir"}), ("test", {"ads-launcher"})]
        )

    def test_unsupported_run_scalar_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "unsupported YAML run"):
            cargo_commands("      - run: *shared_script")

    def test_filters_cover_transitive_workspace_dependencies(self):
        workflow = CI.read_text(encoding="utf-8")
        metadata = load_metadata()
        packages = {pkg["name"]: pkg for pkg in metadata["packages"]}
        every_job = workflow_jobs(CI)[1]
        jobs = windows_jobs(every_job)
        names = {re.search(r"^    name: ([\w-]+)$", job, re.M)[1] for job in jobs}
        self.assertEqual(
            names,
            {
                "shell-check",
                "pty-windows",
                "fs-windows",
                "storage-windows",
                "vault-windows",
                "launcher-windows",
            },
        )
        required = re.search(r"^  ci-ok:\n(?:    .*\n)*?    needs: \[([^\]]+)\]", workflow, re.M)
        self.assertIsNotNone(required)
        self.assertLessEqual(names, {name.strip() for name in required[1].split(",")})

        # O lançador e todo crate com um módulo Windows que usa `unsafe` passam o lint e os testes
        # num job Windows: no Linux esse código nem compila.
        crates = windows_unsafe_crates(packages, metadata) | {"ads-launcher"}
        self.assertEqual(missing_windows_cargo(every_job, crates), [])

        shell_job = job_named(every_job, "shell-check")
        self.assertRegex(
            shell_job,
            r"(?m)^        run: cargo clippy --locked -p ads-shell --all-targets -j 2 -- -D warnings$",
        )

        for job in jobs:
            output = re.search(r"needs\.changes\.outputs\.(\w+) == 'true'", job)
            self.assertIsNotNone(output, job)
            variable = f"{output[1].upper()}_PATHS"
            with self.subTest(filter=variable):
                pattern = re.search(rf"^ +{variable}: '([^']+)'$", workflow, re.M)
                self.assertIsNotNone(pattern)
                path_filter = re.compile(pattern[1])
                pending = set().union(*(names for _, names in cargo_commands(job)))
                self.assertTrue(pending, f"No Cargo packages found for {variable}")
                visited = set()
                while pending:
                    name = pending.pop()
                    visited.add(name)
                    package = packages[name]
                    folder = relative_dir(package["manifest_path"], metadata["workspace_root"])
                    self.assertRegex(f"{folder}/Cargo.toml", path_filter, f"{variable} misses {name}")
                    for source in (ROOT / folder).rglob("*.rs"):
                        self.assertRegex(source.relative_to(ROOT).as_posix(), path_filter, f"{variable} misses {name}")
                        for embedded in re.findall(
                            r'\binclude_(?:str|bytes)!\s*\(\s*"([^"]+\.toml)"',
                            source.read_text(encoding="utf-8"),
                        ):
                            path = (source.parent / embedded).resolve()
                            if path.is_relative_to(ROOT / "defaults"):
                                self.assertRegex(
                                    path.relative_to(ROOT).as_posix(), path_filter, f"{variable} misses {name}"
                                )
                    pending.update(
                        dep["name"]
                        for dep in package["dependencies"]
                        if dep.get("path") and dep["name"] in packages and dep["name"] not in visited
                    )
                if "ads-contracts" in visited:
                    self.assertRegex("contracts/schemas/example.json", path_filter)
                if variable == "SHELL_PATHS":
                    # A janela empacota a interface e o teste dela roda pelo script de fumaça.
                    for path in ("ui/src/main.ts", "tools/smoke_desktop.py"):
                        self.assertRegex(path, path_filter, f"{variable} misses {path}")
                    self.assertNotRegex("tools/smoke_desktop.py.bak", path_filter)
