# Aceite de pacote assinado

Roteiro de aceite, por fixture, do caminho que vai dos ativos de uma publicação em rascunho até um pacote instalável e assinado, conforme a [ADR 0029](adr/0029-installer-v0-1-0.md) ("Partida num PC limpo") e a [ADR 0015](adr/0015-ci-built-artifact-with-verified-self-update.md). Ele diz o que provar, com qual fixture e qual teste já cobre o cenário; não adiciona comportamento.

## Estado e limites

- Uma versão assinada sai em três passos, nesta ordem ([Rascunho de versão](installer.md#rascunho-de-versão)):
  1. **Início, à mão.** O mantenedor dispara o workflow `release-draft.yml` na `develop` e informa a tag da versão.
  2. **Assinatura, durante a execução.** O workflow monta o pacote, assina o manifesto e, com `draft_mode = "create"` em `defaults/release.toml`, cria a release como rascunho.
  3. **Publicação, à mão.** O mantenedor publica o rascunho na interface do GitHub.
- O build de CI (`package.yml`) não lê segredo e não assina nada.
- A lista `trusted` de `defaults/release-keys.toml` traz a chave pública das publicações, que não assina as fixtures. Por isso todo cenário abaixo usa `--public-key <arquivo>` com uma chave de teste, nunca uma chave real; o cenário 6, que exige `trusted` vazia, só é reproduzido pelo teste citado.
- Fixture é sempre sintética: bytes fixos, chave de teste derivada de uma semente fixa, pasta nova e vazia por cenário. Nenhum ativo, chave ou assinatura real entra no repositório, em teste ou em captura de tela.
- O lançador nunca baixa nada; a conferência lê só a pasta já preparada. O passo de partida (download, comparação do SHA-256 da chave e do `ads-launcher.exe`) ainda não existe; ele é uma fatia futura da ADR 0029.

## Ativos de uma versão

Todos obrigatórios, na mesma pasta, com o mesmo prefixo `ads-<versão>`:

| Ativo | Papel | Quem gera hoje |
|---|---|---|
| `ads-<versão>.zip` | Pacote (lançador, daemon, host de terminal, casca e programas da linha de status e do hook de papel) | CI (`tools/package/build_package.py build`) |
| `ads-<versão>.update.json` | Manifesto `urn:ads:record:update-manifest:1`, SHA-256 por arquivo | CI |
| `ads-<versão>.update.json.sig` | Assinatura Ed25519 dos bytes exatos do manifesto, base64 numa linha | CI: `release-draft.yml`, com o segredo `UPDATE_SIGNING_KEY`; `package.yml` não assina |

A chave pública não é ativo da publicação nem entra no zip. O CI também grava `ads-<versão>.manifest.json`, o manifesto de montagem usado por `build_package.py verify`; ele não faz parte da conferência do lançador.

## Ordem da conferência

Fixa; a primeira falha bloqueia o pacote e nada é gravado. Na instalação real, o comando encerra com `package blocked, nothing was changed: <motivo>` e código diferente de zero; na simulação (`--installer-plan`), o código é zero e o passo `verify_package` sai com a ação `blocked_package` e o motivo no JSON:

1. leitura da chave e da assinatura (tamanho limitado, base64);
2. assinatura Ed25519 estrita sobre os bytes do manifesto;
3. manifesto válido e pasta extraída contra ele (SHA-256, arquivo faltando ou sobrando, caminho inseguro, link ou ponto de reanálise, tetos de tamanho);
4. só então pastas, cópia, conferência da cópia e o ponteiro atômico.

## Cenários de aceite

Preparo comum: pasta nova e vazia; extrair o zip numa irmã `ads-<versão>`, de modo que `ads-<versão>.update.json` e o `.sig` fiquem ao lado dela; não executar nada de dentro da pasta extraída antes da conferência.

| # | Fixture | Comando | Resultado esperado | Teste que já cobre |
|---|---|---|---|---|
| 1 | Três ativos íntegros, assinados pela chave de teste | `--installer-plan --package <pasta> --public-key <chave>` | Passo `verify_package` sem `reason`; resto do plano igual ao plano sem `--package` | `crates/launcher/tests/installer_plan_package.rs::an_intact_package_adds_one_verification_step` |
| 2 | Idem, instalação real | `--installer-apply --consent --package <pasta> --public-key <chave>` | Passo `install_package: done`, ponteiro `current` na versão, diário com o recibo | `installer_apply_tests.rs::a_checked_package_is_installed_and_made_current` |
| 3 | Manifesto assinado por outra chave | mesmos comandos | `manifest signature does not match the public key`; nada gravado | `installer_plan_package.rs::a_manifest_signed_by_another_key_blocks_the_package`; `installer_apply_tests.rs::a_package_whose_manifest_signature_does_not_match_writes_nothing_and_fails`; `update_command_tests/refusals.rs` |
| 4 | Sem `.sig` | mesmos comandos | `manifest signature cannot be read`; nada gravado | `verify_tests.rs::refuses_a_manifest_without_a_signature`; `update_command_tests/refusals.rs` |
| 5 | Sem arquivo de chave, ou chave que não é base64 Ed25519 | `--public-key <arquivo>` | `public key cannot be read` ou `public key is not a base64 Ed25519 public key` | `verify_tests.rs::refuses_a_missing_or_malformed_public_key` |
| 6 | Sem `--public-key` e `trusted` vazia (lista montada pelo teste, não a configuração distribuída) | `--installer-plan --package <pasta>` | `no release public key is embedded in the launcher; pass --public-key` | `verify_tests.rs::embedded_keys_ignore_a_key_file_beside_the_launcher` |
| 7 | Chave presente em `revoked` | com a chave revogada | `public key is revoked`, em qualquer fonte | `verify_tests.rs::refuses_a_revoked_key_from_any_source` |
| 8 | Arquivo listado no manifesto ausente da pasta | mesmos comandos | `file listed in manifest is missing: <caminho>` | `verify_tests.rs::refuses_a_listed_file_that_is_missing` |
| 9 | Arquivo extra fora do manifesto | mesmos comandos | `file not listed in manifest: <caminho>` | `verify_tests.rs::refuses_an_unlisted_file_in_a_new_folder` |
| 10 | Arquivo alterado depois da assinatura | mesmos comandos | `digest does not match manifest: <caminho>`; nada gravado | `installer_plan_package.rs::an_altered_file_blocks_the_package`; `installer_apply_tests.rs::a_blocked_package_writes_nothing_and_fails` |
| 11 | Pasta do pacote ausente | `--package <inexistente>` | `package folder cannot be read`; a pasta não é criada | `installer_plan_package.rs::a_missing_folder_blocks_the_package` |
| 12 | Manifesto ausente ou que não é um manifesto de atualização | `--manifest <arquivo>` | `manifest cannot be read` ou `manifest is not a valid update manifest`, sem citar o conteúdo | `installer_plan_package.rs::the_manifest_can_be_named_and_a_bad_one_is_not_quoted` |
| 13 | Subpasta que é link ou ponto de reanálise | mesmos comandos | `package blocked`; nada gravado | `installer_apply_tests.rs::a_package_with_a_folder_link_is_blocked_and_writes_nothing` |

Critérios comuns a todo cenário de recusa: em `--installer-apply`, código de saída diferente de zero e `nothing was changed`; em `--installer-plan`, código zero e ação `blocked_package` com o motivo. Em ambos, nenhuma pasta criada em `%LOCALAPPDATA%` e nenhuma citação do conteúdo da chave, da assinatura ou do manifesto na mensagem.

## Lacunas conhecidas

- A comparação do SHA-256 da chave com o valor publicado no repositório (etapa 4a da ADR 0029) não existe no lançador.
- Ainda não há publicação assinada; o cenário de ponta a ponta com ativos reais fica para a fatia de publicação.
- Os cenários 2 a 13 rodam no lançador com fixtures criadas pelos próprios testes; não há ainda um script que monte os três ativos a partir da saída de `build_package.py` e execute a tabela inteira.

## Como repetir

```text
cargo test -p ads-launcher -j 2
python -m unittest discover -s tools -p "test_build_package*.py"
```
