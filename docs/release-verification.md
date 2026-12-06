# Verificação de uma publicação

Este guia diz como conferir uma publicação antes de executar qualquer coisa dela e o que fazer com o aviso do Windows. Segue os itens 2 e 5 da [ADR 0029](adr/0029-installer-v0-1-0.md).

## Estado atual

**Ainda não há publicação assinada.** Não existe chave pública publicada nem SHA-256 confiável do lançador. Os campos abaixo ficam em branco de propósito e os valores reais entram nesta página, na `develop`, na primeira publicação assinada. Nenhum valor de exemplo aqui deve ser usado como chave. Chave privada nunca entra no repositório.

## Chave pública de assinatura

| Campo | Valor |
|---|---|
| Algoritmo | Ed25519 (32 bytes em base64) |
| Chave pública | _não publicada ainda_ |
| SHA-256 da chave pública | _não publicado ainda_ |

Esta página fica no repositório, em canal diferente dos ativos da publicação. Quem controla só os ativos da publicação não troca a chave. Compare o SHA-256 com o desta página e com o da página do projeto; se divergirem, pare.

## Por que a chave não vem no pacote

A chave pública (`update-signing.pub`) nunca entra no ZIP e nunca é lida de dentro da pasta do pacote. O ZIP só contém o que o manifesto lista, e uma chave dentro do pacote seria confirmada por ela mesma. Por isso a chave é entregue ao lançador por `--public-key`, com o arquivo obtido desta página, e não pelo padrão `update-signing.pub`, que no primeiro uso apontaria para a pasta do pacote.

## Conferir os SHA-256

1. Baixe os três ativos (`ads-<versão>.zip`, `ads-<versão>.update.json`, `ads-<versão>.update.json.sig`) para uma pasta nova e vazia.
2. Extraia o ZIP numa pasta irmã `ads-<versão>`. Não execute nada de dentro dela ainda.
3. Calcule o SHA-256 da chave pública que você salvou:

   ```powershell
   Get-FileHash -LiteralPath .\update-signing.pub -Algorithm SHA256
   ```

4. Calcule o SHA-256 do lançador extraído:

   ```powershell
   Get-FileHash -LiteralPath .\ads-<versão>\ads-launcher.exe -Algorithm SHA256
   ```

5. Compare cada resultado com o valor publicado nesta página. Só continue se forem idênticos. O lançador é quem confere o resto, mas vem do mesmo download: sem esta comparação, um pacote adulterado inteiro passaria.
6. Rode a simulação, que não grava nada: `--installer-plan --package ... --public-key ...`. Sem erro, rode `--installer-apply --consent`.

## Aviso do Windows

O instalador não tem certificado de código. O Windows (SmartScreen) pode mostrar "O Windows protegeu o computador" ou "Editor desconhecido". O aviso não indica adulteração: ele existe porque não há certificado. A proteção do conteúdo vem do manifesto assinado e dos SHA-256, não do aviso.

Para continuar de propósito, só depois de conferir os hashes da seção anterior:

1. Na janela de aviso, escolha **Mais informações**.
2. Confira que o nome do arquivo é o esperado.
3. Escolha **Executar assim mesmo**.

Se algum hash divergir, não continue. Não há instalação sem administrador a desfazer: o instalador não eleva privilégios, não altera `PATH` nem registro.
