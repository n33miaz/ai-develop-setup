# Verificação de uma publicação

Este guia diz como conferir uma publicação antes de executar qualquer coisa dela e o que fazer com o aviso do Windows. Segue os itens 2 e 5 da [ADR 0029](adr/0029-installer-v0-1-0.md).

## Estado atual

**Ainda não há publicação assinada.** A chave pública de assinatura está publicada abaixo e embutida no lançador (lista `trusted` de `defaults/release-keys.toml`). O SHA-256 confiável do lançador entra nesta página na primeira publicação assinada. Chave privada nunca entra no repositório.

## Chave pública de assinatura

| Campo | Valor |
|---|---|
| Algoritmo | Ed25519 (32 bytes em base64) |
| Chave pública | `+7VdRCSsy4EX6NlEb5+0jdFKKnyRy9O2MBvXtKSyVv4=` |
| SHA-256 dos 32 bytes da chave | `d2f22278e4a51c554e570ae1aa7dabbcf16aece9bc85e03145f3f734b46fd0b5` |

Esta página fica no repositório, em canal diferente dos ativos da publicação. Quem controla só os ativos da publicação não troca a chave. Compare o SHA-256 com o desta página e com o da página do projeto; se divergirem, pare.

## Por que a chave não vem no pacote

A chave pública (`update-signing.pub`) nunca entra no ZIP e nunca é lida de dentro da pasta do pacote. O ZIP só contém o que o manifesto lista, e uma chave dentro do pacote seria confirmada por ela mesma. Por isso a chave é entregue ao lançador por `--public-key`, com o arquivo obtido desta página, e não pelo padrão `update-signing.pub`, que no primeiro uso apontaria para a pasta do pacote.

## Conferir a origem dos ativos

Cada ativo leva um atestado de origem, assinado pelo GitHub e guardado fora da publicação, que liga o SHA-256 do arquivo à execução do workflow `release-draft.yml` que o gerou. A conferência é opcional, vem depois do download e antes de extrair o ZIP (passos 1 e 2 da próxima seção), e pede o [GitHub CLI](https://cli.github.com/) com uma conta conectada (`gh auth login`). Na pasta de downloads, repita para os três ativos:

```powershell
gh attestation verify .\ads-<versão>.zip --repo n33miaz/ai-develop-setup --signer-workflow n33miaz/ai-develop-setup/.github/workflows/release-draft.yml --source-ref refs/heads/develop --deny-self-hosted-runners
```

O comando termina com código zero só se o arquivo saiu daquele workflow, disparado na `develop`. Se falhar, pare e não execute nada do pacote.

O commit no atestado é o do disparo do workflow. O commit de que o pacote foi compilado é o campo `commit` do `.update.json`; os dois diferem quando a tag já existia num commit anterior da `develop`. O atestado diz de onde o arquivo veio e não substitui a assinatura do manifesto, que é o que o lançador confere.

## Conferir os SHA-256

1. Baixe os três ativos (`ads-<versão>.zip`, `ads-<versão>.update.json`, `ads-<versão>.update.json.sig`) para uma pasta nova e vazia.
2. Extraia o ZIP numa pasta `ads-<versão>` dentro da pasta de downloads, ao lado do `.update.json` e do `.sig`; o lançador procura o manifesto nessa pasta, com o nome da pasta de extração. Não execute nada de dentro dela ainda, e não abra nenhum `.exe` pelo Explorer (duplo clique): sem argumentos, o lançador não confere o manifesto e inicia os executáveis da pasta extraída.
3. Salve a chave pública desta página como `update-signing.pub` e calcule o SHA-256 dos 32 bytes da chave, o mesmo valor que o resumo da execução que assinou a publicação mostra (Windows PowerShell 5.1 ou PowerShell 7):

   ```powershell
   Set-Content -LiteralPath .\update-signing.pub -Value '+7VdRCSsy4EX6NlEb5+0jdFKKnyRy9O2MBvXtKSyVv4=' -Encoding Ascii
   $key = [Convert]::FromBase64String((Get-Content -Raw -LiteralPath .\update-signing.pub).Trim())
   -join ([Security.Cryptography.SHA256]::Create().ComputeHash($key) | ForEach-Object { $_.ToString('x2') })
   ```

4. Calcule o SHA-256 do lançador extraído:

   ```powershell
   Get-FileHash -LiteralPath .\ads-<versão>\ads-launcher.exe -Algorithm SHA256
   ```

5. Compare cada resultado com o valor publicado nesta página. Só continue se forem idênticos. O lançador é quem confere o resto, mas vem do mesmo download: sem esta comparação, um pacote adulterado inteiro passaria.
6. Na pasta de downloads, rode a simulação, que não grava nada. O comando é explícito, com o pacote e a chave:

   ```powershell
   .\ads-<versão>\ads-launcher.exe --installer-plan --package .\ads-<versão> --public-key .\update-signing.pub
   ```

7. A saída é JSON e o código de saída é zero mesmo quando o pacote é rejeitado. Confira que o passo com `"id": "verify_package"` tem `"action": "verify_package"`. Se a ação for `blocked_package`, ou se o passo não existir, pare e não instale.
8. Só então aplique, repetindo os mesmos caminhos de pacote e de chave da simulação; sem eles, a aplicação não verifica nem instala o pacote baixado:

   ```powershell
   .\ads-<versão>\ads-launcher.exe --installer-apply --consent --package .\ads-<versão> --public-key .\update-signing.pub
   ```

Os cenários de recusa (chave trocada, assinatura ou arquivo faltando, arquivo alterado) e os testes que os cobrem estão em [signed-package-acceptance.md](signed-package-acceptance.md). A publicação continua manual.

## Aviso do Windows

O instalador não tem certificado de código. O Windows (SmartScreen) pode mostrar "O Windows protegeu o computador" ou "Editor desconhecido". O aviso não indica adulteração: ele existe porque não há certificado. A proteção do conteúdo vem do manifesto assinado e dos SHA-256, não do aviso.

Se o aviso aparecer depois de abrir um `.exe` pelo Explorer, cancele: feche a janela de aviso sem escolher **Executar assim mesmo**. Aberto assim, o lançador não confere o manifesto assinado e inicia os executáveis da pasta extraída. Cancele a abertura e siga a verificação explícita da seção anterior, pelo PowerShell, com `--installer-plan` e `--installer-apply`.

Se algum hash divergir, não continue. Não há instalação sem administrador a desfazer: o instalador não eleva privilégios, não altera `PATH` nem registro.
