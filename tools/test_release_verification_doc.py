import base64
import hashlib
import re
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_testkit import WORKFLOWS, _block, repository_files, workflow_events, workflow_secrets  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
DOC = ROOT / "docs" / "release-verification.md"
CLEAN_PC = ROOT / "docs" / "clean-pc-test.md"
ACCEPTANCE = ROOT / "docs" / "signed-package-acceptance.md"
RELEASE_KEYS = ROOT / "defaults" / "release-keys.toml"

# Documents that tell the reader whether a package signature can be checked.
KEY_LIST_DOCS = (
    "SECURITY.md",
    "CONTRIBUTING.md",
    "docs/getting-started.md",
    "docs/installer.md",
    "docs/modules.md",
    "docs/release-verification.md",
    "docs/risks.md",
    "docs/signed-package-acceptance.md",
)
# The claim stays inside one clause, so a sentence about another empty list does not match.
EMPTY_KEY_LIST = re.compile(
    r"chaves? [^.;:\n]{0,60}\(lista (?:ainda )?vazia\)"
    r"|lista (?:de chaves(?! revogadas)|`trusted`)[^.;:,\n]{0,60}\bvazia\b"
    r"|não há (?:nenhuma )?chaves? (?:de lançamento|embutidas?|confiáve(?:l|is))",
    re.IGNORECASE,
)

PRIVATE_MARKERS = ("PRIVATE KEY", "BEGIN OPENSSH", "BEGIN PGP PRIVATE", "BEGIN RSA")


def text_by_workflow(text):
    """Each workflow name and the text after it, up to the next name or the end of the sentence; None is no name."""
    for sentence in re.split(r"\n|\. ", text):
        parts = [None, *re.split(r"`([\w-]+\.ya?ml)`", sentence)]
        yield from zip(parts[::2], parts[1::2])


class ReleaseVerificationDocTest(unittest.TestCase):
    def setUp(self):
        self.assertTrue(DOC.is_file(), "docs/release-verification.md missing")
        self.text = DOC.read_text(encoding="utf-8")

    def test_required_sections(self):
        for needle in (
            "Chave pública de assinatura",
            "SHA-256 do lançador",
            "ads-launcher.exe",
            "Get-FileHash",
            "--public-key",
            "Aviso do Windows",
            "SmartScreen",
        ):
            self.assertIn(needle, self.text)

    def test_states_no_release_yet(self):
        self.assertIn("Ainda não há publicação assinada", self.text)

    def _trusted_key(self):
        with RELEASE_KEYS.open("rb") as handle:
            trusted = tomllib.load(handle)["trusted"]
        self.assertEqual(len(trusted), 1)
        raw = base64.b64decode(trusted[0], validate=True)
        self.assertEqual(len(raw), 32)
        return trusted[0], hashlib.sha256(raw).hexdigest()

    def test_publishes_the_embedded_key_and_its_hash(self):
        key, digest = self._trusted_key()
        self.assertIn(f"| Chave pública | `{key}` |", self.text)
        self.assertIn(f"| SHA-256 dos 32 bytes da chave | `{digest}` |", self.text)

    def test_no_private_key_material(self):
        for marker in PRIVATE_MARKERS:
            self.assertNotIn(marker, self.text)

    def test_no_other_key_like_value(self):
        key, digest = self._trusted_key()
        self.assertEqual(set(re.findall(r"[A-Za-z0-9+/]{43}=", self.text)), {key})
        self.assertEqual(set(re.findall(r"\b[0-9a-fA-F]{64}\b", self.text)), {digest})

    def _command_lines(self, flag):
        return [
            line
            for line in self.text.splitlines()
            if flag in line and "ads-launcher.exe" in line
        ]

    def test_plan_command_is_explicit(self):
        lines = self._command_lines("--installer-plan")
        self.assertTrue(lines, "no explicit --installer-plan command")
        for line in lines:
            self.assertIn("--package", line)
            self.assertIn("--public-key", line)

    def test_apply_repeats_package_and_key(self):
        plans = self._command_lines("--installer-plan")
        applies = self._command_lines("--installer-apply")
        self.assertTrue(applies, "no explicit --installer-apply command")
        for line in applies:
            self.assertIn("--consent", line)
            for flag in ("--package", "--public-key"):
                self.assertRegex(line, flag + r" \S+")
        def args(line):
            return re.findall(r"--(?:package|public-key) (\S+)", line)
        self.assertEqual(args(plans[0]), args(applies[0]))

    def test_checks_verify_action_before_apply(self):
        self.assertIn('"id": "verify_package"', self.text)
        self.assertIn('"action": "verify_package"', self.text)
        self.assertIn("blocked_package", self.text)
        self.assertLess(
            self.text.index('"action": "verify_package"'),
            self.text.index("--installer-apply"),
        )

    def test_cancel_explorer_launch(self):
        self.assertIn("Explorer", self.text)
        self.assertRegex(self.text, r"(?i)cancele")
        self.assertNotRegex(self.text, r"(?i)escolha \*\*executar assim mesmo")

    def test_extraction_layout_is_inside_download_folder(self):
        self.assertNotIn("irmã", self.text)
        self.assertRegex(self.text, r"dentro da pasta de downloads")
        self.assertIn(".update.json", self.text)

    def test_documents_the_build_attestation_check(self):
        lines = [line.strip() for line in self.text.splitlines() if line.strip().startswith("gh attestation verify ")]
        self.assertEqual(len(lines), 1)
        [line] = lines
        self.assertRegex(line, r" --repo (\S+) --signer-workflow \1/\.github/workflows/release-draft\.yml( |$)")
        self.assertIn(" --source-ref refs/heads/develop", line)
        self.assertIn(" --deny-self-hosted-runners", line)
        self.assertLess(self.text.index(line), self.text.index("--installer-plan --package"))

    def test_no_personal_data(self):
        self.assertIsNone(re.search(r"[\w.+-]+@[\w-]+\.[\w.-]+", self.text))
        self.assertIsNone(re.search(r"(?i)[a-z]:[\\/]+users[\\/]", self.text))
        self.assertIsNone(re.search(r"/(?:home|Users)/\w+", self.text))

    def test_clean_pc_links_to_guide(self):
        self.assertIn("release-verification.md", CLEAN_PC.read_text(encoding="utf-8"))


class EmbeddedKeyListClaimTest(unittest.TestCase):
    def test_no_document_says_a_filled_key_list_is_empty(self):
        with RELEASE_KEYS.open("rb") as handle:
            trusted = tomllib.load(handle)["trusted"]
        if not trusted:
            self.skipTest("the key list is empty")
        for name in KEY_LIST_DOCS:
            text = (ROOT / name).read_text(encoding="utf-8")
            with self.subTest(document=name):
                self.assertEqual([m.group() for m in EMPTY_KEY_LIST.finditer(text)], [])

    def test_recognizes_the_claim_and_nothing_else(self):
        for claim in (
            "a lista de chaves embutidas está vazia",
            "com as chaves de lançamento embutidas (lista ainda vazia)",
            "a lista `trusted` continua vazia",
            "Não há chave embutida no lançador",
        ):
            self.assertRegex(claim, EMPTY_KEY_LIST)
        for other in (
            "a lista de chaves embutidas tem a chave de lançamento",
            "a lista de chaves revogadas está vazia",
            "chave revogada ou nenhuma chave embutida gera `blocked_package`",
            "Sem alternativa elegível, a proposta fica vazia",
            "a lista de chaves é lida antes; a fila começa vazia",
        ):
            self.assertNotRegex(other, EMPTY_KEY_LIST)


class SignedPackageAcceptanceDocTest(unittest.TestCase):
    def setUp(self):
        self.text = ACCEPTANCE.read_text(encoding="utf-8")

    def test_does_not_deny_that_ci_signs(self):
        for name in (*KEY_LIST_DOCS, "crates/launcher/README.md"):
            text = " ".join((ROOT / name).read_text(encoding="utf-8").split())
            for claim in (
                r"CI (?:ainda )?não assina",
                r"não há assinatura no CI",
                r"manual, fora do CI",
                r"assinatura do manifesto no CI (?:é|são) entregas? seguintes?",
            ):
                with self.subTest(document=name, claim=claim):
                    self.assertNotRegex(text, "(?i)" + claim)

    def test_pairs_each_workflow_with_the_secret_it_reads(self):
        rows = [
            line
            for line in self.text.splitlines()
            if line.startswith("| `ads-<versão>.update.json.sig` |")
        ]
        self.assertEqual(len(rows), 1)
        pairs = {name: set(re.findall(r"`([A-Z_]+_KEY)`", text)) for name, text in text_by_workflow(rows[0]) if name}
        self.assertIn("release-draft.yml", pairs)
        read = workflow_secrets()
        for name, secrets in pairs.items():
            with self.subTest(workflow=name):
                self.assertEqual(secrets, read[name])

    def test_states_the_manual_start_the_signing_and_the_manual_publication(self):
        source = (WORKFLOWS / "release-draft.yml").read_text(encoding="utf-8")
        _, trigger = _block(source, 0, "on")
        self.assertEqual(workflow_events(source), ["workflow_dispatch"])
        self.assertIsNotNone(_block("\n".join(trigger), 6, "tag"))
        self.assertRegex(
            self.text,
            r"1\. \*\*Início, à mão\.\*\* [^\n]*`release-draft\.yml`[^\n]*\btag\b[^\n]*\n"
            r" *2\. \*\*Assinatura, durante a execução\.\*\* [^\n]*\n"
            r" *3\. \*\*Publicação, à mão\.\*\* ",
        )
        self.assertNotRegex(self.text, r"(?i)(?:só|somente|apenas) a publicação é manual")


class SigningKeyNameTest(unittest.TestCase):
    def test_every_signing_key_in_a_document_follows_the_workflow_that_reads_it(self):
        read = workflow_secrets()
        for name in repository_files():
            if name.endswith(".md"):
                for workflow, text in text_by_workflow((ROOT / name).read_text(encoding="utf-8")):
                    named = set(re.findall(r"`(\w+_SIGNING_KEY)`", text))
                    with self.subTest(document=name, workflow=workflow):
                        self.assertEqual(named - read.get(workflow, set()), set())


class WorkflowReaderTest(unittest.TestCase):
    def test_reads_the_secrets_of_the_expressions_of_each_workflow(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch("workflow_testkit.WORKFLOWS", Path(folder)):
            Path(folder, "a.yml").write_text(
                "run: echo secrets.TEXT ${{ secrets.DOT }} ${{ needs.secrets.result }}\n", encoding="utf-8"
            )
            Path(folder, "b.yaml").write_text("key: ${{ secrets['INDEX'] != '' }}\n", encoding="utf-8")
            self.assertEqual(workflow_secrets(), {"a.yml": {"DOT"}, "b.yaml": {"INDEX"}})

    def test_reads_an_event_written_in_quotes(self):
        self.assertEqual(workflow_events('on:\n  workflow_dispatch:\n  "push": {}\n'), ["workflow_dispatch", "push"])


if __name__ == "__main__":
    unittest.main()
