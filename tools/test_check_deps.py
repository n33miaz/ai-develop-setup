import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_deps  # noqa: E402

ROOT = "/repo"


def package(name, folder, deps=()):
    return {
        "name": name,
        "manifest_path": "%s/%s/Cargo.toml" % (ROOT, folder),
        "dependencies": [{"name": d, "kind": k} for d, k in deps],
    }


MATRIX = {
    "a-contracts": {"path": "crates/contracts", "allow": []},
    "a-core": {
        "path": "crates/core",
        "allow": ["a-contracts"],
        "forbid_external": ["rusqlite"],
    },
    "a-storage": {"path": "crates/storage", "allow": ["a-contracts"]},
}


def metadata(*packages):
    return {"workspace_root": ROOT, "packages": list(packages)}


def graph(core_deps=()):
    return metadata(
        package("a-contracts", "crates/contracts"),
        package("a-core", "crates/core", core_deps),
        package("a-storage", "crates/storage", [("a-contracts", None)]),
    )


ALL = {"normal", "build", "dev"}


class CheckGraph(unittest.TestCase):
    def test_allowed_edges_pass(self):
        meta = graph([("a-contracts", None), ("serde", None)])
        self.assertEqual(check_deps.check_graph(meta, ALL, MATRIX), [])

    def test_internal_edge_outside_the_matrix_fails(self):
        meta = graph([("a-storage", None)])
        problems = check_deps.check_graph(meta, ALL, MATRIX)
        self.assertEqual(len(problems), 1)
        self.assertIn("a-core -> a-storage", problems[0])

    def test_dev_dependency_counts_by_default(self):
        meta = graph([("a-storage", "dev")])
        self.assertEqual(len(check_deps.check_graph(meta, ALL, MATRIX)), 1)
        self.assertEqual(check_deps.check_graph(meta, {"normal", "build"}, MATRIX), [])

    def test_dev_only_crate_passes_as_dev_and_fails_otherwise(self):
        matrix = dict(MATRIX, **{"a-core": dict(MATRIX["a-core"], dev_allow=["a-storage"])})
        self.assertEqual(check_deps.check_graph(graph([("a-storage", "dev")]), ALL, matrix), [])
        for kind in ("normal", "build"):
            problems = check_deps.check_graph(graph([("a-storage", kind)]), ALL, matrix)
            self.assertEqual(len(problems), 1)
            self.assertIn("a-core -> a-storage (%s dependency" % kind, problems[0])
            self.assertIn("only as a dev-dependency", problems[0])

    def test_forbidden_external_library_fails(self):
        meta = graph([("rusqlite", None)])
        problems = check_deps.check_graph(meta, ALL, MATRIX)
        self.assertEqual(len(problems), 1)
        self.assertIn("forbidden external", problems[0])

    def test_crate_missing_from_the_matrix_fails(self):
        meta = graph()
        meta["packages"].append(package("a-new", "crates/new"))
        problems = check_deps.check_graph(meta, ALL, MATRIX)
        self.assertEqual(len(problems), 1)
        self.assertIn("a-new", problems[0])

    def test_matrix_entry_without_crate_fails(self):
        meta = metadata(package("a-contracts", "crates/contracts"))
        problems = check_deps.check_graph(meta, ALL, {k: MATRIX[k] for k in ("a-contracts", "a-core")})
        self.assertEqual(len(problems), 1)
        self.assertIn("a-core", problems[0])

    def test_moved_crate_fails(self):
        meta = metadata(
            package("a-contracts", "crates/moved"),
        )
        problems = check_deps.check_graph(meta, ALL, {"a-contracts": MATRIX["a-contracts"]})
        self.assertEqual(len(problems), 1)
        self.assertIn("crates/moved", problems[0])


class Docs(unittest.TestCase):
    def test_doc_is_deterministic_and_lists_every_crate(self):
        text = check_deps.render_doc(ALL, MATRIX)
        self.assertEqual(text, check_deps.render_doc(ALL, MATRIX))
        for name in MATRIX:
            self.assertIn("`%s`" % name, text)

    def test_modules_map_flags_missing_crate(self):
        self.assertEqual(check_deps.check_modules_map(MATRIX, "`a-contracts` `a-core` `a-storage`"), [])
        self.assertEqual(len(check_deps.check_modules_map(MATRIX, "`a-contracts` `a-core`")), 1)


class CheckCommand(unittest.TestCase):
    def setUp(self):
        _, self.crates = check_deps.load_matrix(check_deps.MATRIX)
        self.packages = {
            name: package(name, rule["path"]) for name, rule in self.crates.items()
        }

    def write_fixture(self, contents):
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=check_deps.ROOT, delete=False
        ) as fixture:
            path = Path(fixture.name)
            self.addCleanup(path.unlink)
            fixture.write(contents)
        return str(path)

    def run_check(self, *args):
        metadata_path = self.write_fixture(json.dumps(metadata(*self.packages.values())))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            status = check_deps.main(["check", "--metadata", metadata_path, *args])
        return status, output.getvalue()

    def assert_violation(self, diagnostic, *args):
        status, output = self.run_check(*args)
        self.assertEqual(status, 1, output)
        violation, summary = output.splitlines()
        self.assertTrue(violation.startswith("VIOLATION: " + diagnostic), output)
        self.assertEqual(summary, "dependency rule: 1 violation(s)")

    def test_check_accepts_valid_metadata(self):
        status, output = self.run_check()
        self.assertEqual(status, 0, output)
        self.assertEqual(output, "dependency rule: ok (%d crates)\n" % len(self.crates))

    def test_check_rejects_missing_module_entry(self):
        modules_path = self.write_fixture(
            "\n".join(f"- `{name}`" for name in self.crates if name != "ads-core")
        )
        self.assert_violation("ads-core has no entry in docs/modules.md", "--modules", modules_path)

    def test_check_rejects_core_dependency_on_adapter(self):
        self.packages["ads-core"]["dependencies"].append({"name": "ads-adapter-fs", "kind": None})
        self.assert_violation("ads-core -> ads-adapter-fs (normal dependency not allowed;")

    def test_check_rejects_crate_in_unknown_folder(self):
        self.packages["ads-core"] = package("ads-core", "crates/unregistered")
        self.assert_violation("ads-core lives in crates/unregistered but the matrix says crates/core")


WORKSPACE_LINTS = {
    "rust": {"unsafe_code": "forbid"},
    "clippy": {"dbg_macro": "warn", "todo": "warn"},
}


def copied(**changes):
    lints = {table: dict(rules) for table, rules in WORKSPACE_LINTS.items()}
    lints["rust"]["unsafe_code"] = "deny"
    for table, rules in changes.items():
        lints[table] = rules
    return {"lints": lints}


class CheckLints(unittest.TestCase):
    def test_inherited_and_faithful_copies_pass(self):
        manifests = {"a-core": {"lints": {"workspace": True}}, "a-shell": copied()}
        self.assertEqual(check_deps.check_lints(WORKSPACE_LINTS, manifests), [])

    def test_copy_missing_a_workspace_lint_fails(self):
        manifests = {"a-shell": copied(clippy={"dbg_macro": "warn"})}
        problems = check_deps.check_lints(WORKSPACE_LINTS, manifests)
        self.assertEqual(len(problems), 1)
        self.assertIn("a-shell", problems[0])

    def test_copy_missing_a_workspace_table_fails(self):
        manifests = {"a-shell": {"lints": {"rust": {"unsafe_code": "deny"}}}}
        self.assertEqual(len(check_deps.check_lints(WORKSPACE_LINTS, manifests)), 1)

    def test_unsafe_code_cannot_be_relaxed_below_deny(self):
        manifests = {"a-shell": copied(rust={"unsafe_code": "allow"})}
        self.assertEqual(len(check_deps.check_lints(WORKSPACE_LINTS, manifests)), 1)

    def test_crate_without_lints_fails(self):
        self.assertEqual(len(check_deps.check_lints(WORKSPACE_LINTS, {"a-core": {}})), 1)


class RealRepository(unittest.TestCase):
    def test_launcher_cannot_depend_on_core(self):
        _, crates = check_deps.load_matrix(check_deps.MATRIX)
        self.assertNotIn("ads-core", crates["ads-launcher"]["allow"])

    def test_launcher_takes_testkit_only_as_a_dev_dependency(self):
        kinds, crates = check_deps.load_matrix(check_deps.MATRIX)
        allowed = [(name, "normal") for name in crates["ads-launcher"].get("allow", [])]

        def launcher(*deps):
            return metadata(
                *[package(name, rule["path"]) for name, rule in crates.items() if name != "ads-launcher"],
                package("ads-launcher", crates["ads-launcher"]["path"], allowed + list(deps)),
            )

        self.assertEqual(check_deps.check_graph(launcher(("ads-testkit", "dev")), kinds, crates), [])
        problems = check_deps.check_graph(launcher(("ads-testkit", "normal")), kinds, crates)
        self.assertEqual(len(problems), 1)
        self.assertIn("ads-launcher -> ads-testkit", problems[0])

    def test_every_crate_follows_the_workspace_lints(self):
        metadata = {
            "workspace_root": str(check_deps.ROOT),
            "packages": [
                {"name": path.parent.name, "manifest_path": str(path)}
                for path in check_deps.ROOT.glob("crates/**/Cargo.toml")
                if "target" not in path.parts and "node_modules" not in path.parts
            ],
        }
        self.assertEqual(check_deps.check_lints(*check_deps.load_manifests(metadata)), [])


    def test_matrix_file_is_valid(self):
        kinds, crates = check_deps.load_matrix(check_deps.MATRIX)
        self.assertTrue(kinds <= check_deps.KINDS)
        for name, rule in crates.items():
            allow, dev_allow = rule.get("allow", []), rule.get("dev_allow", [])
            for dep in allow + dev_allow:
                self.assertIn(dep, crates, "%s allows unknown crate %s" % (name, dep))
            self.assertNotIn(name, allow + dev_allow)
            self.assertEqual(set(allow) & set(dev_allow), set(), "%s lists a crate in both keys" % name)

    def test_launcher_paths_covers_all_internal_deps(self):
        """LAUNCHER_PATHS in ci.yml must cover every internal dep of ads-launcher.

        ads-launcher allows ads-contracts, ads-child-env and ads-private-dir, and
        ads-testkit as a dev-dependency (defaults/dependency-matrix.toml). The CI trigger pattern must include the
        source tree for each of those crates plus the top-level contracts/ folder
        (JSON Schemas used by ads-contracts). Without crates/contracts/ and
        contracts/ in LAUNCHER_PATHS the launcher-windows job is not triggered when
        only contracts change, violating the dependency contract.
        """
        import re
        import tomllib

        ci_path = check_deps.ROOT / ".github" / "workflows" / "ci.yml"
        ci_text = ci_path.read_text(encoding="utf-8")

        # Extract the value of LAUNCHER_PATHS from the workflow file.
        m = re.search(r"LAUNCHER_PATHS:\s*'([^']+)'", ci_text)
        self.assertIsNotNone(m, "LAUNCHER_PATHS not found in %s" % ci_path)
        launcher_pattern = m.group(1)

        _, crates = check_deps.load_matrix(check_deps.MATRIX)
        launcher = crates.get("ads-launcher", {})
        launcher_allow = launcher.get("allow", []) + launcher.get("dev_allow", [])

        # Build the set of source paths that must be covered: crate folder + contracts/.
        required_paths = []
        for dep in launcher_allow:
            dep_path = crates[dep]["path"]  # e.g. "crates/contracts"
            required_paths.append(dep_path + "/")
        # The top-level contracts/ folder holds the JSON Schemas consumed by ads-contracts.
        required_paths.append("contracts/")

        missing = []
        for path in required_paths:
            if not re.search(launcher_pattern, path):
                missing.append(path)

        self.assertEqual(
            missing,
            [],
            "LAUNCHER_PATHS does not cover these dependency paths: %s\n"
            "Add them to LAUNCHER_PATHS in .github/workflows/ci.yml." % missing,
        )


if __name__ == "__main__":
    unittest.main()
