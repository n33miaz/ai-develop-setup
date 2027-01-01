# Diagnóstico e recuperação do instalador

Guia de diagnóstico para `--installer-apply`, `--update` e `--rollback-apply` do lançador. Cobre só o que o código atual faz; o contrato completo está em [crates/launcher/README.md](../crates/launcher/README.md) e a decisão em [ADR 0029](adr/0029-installer-v0-1-0.md).

## Pacote bloqueado

Antes de ler o diário ou rodar qualquer passo, o lançador confere a assinatura do manifesto e a pasta do pacote. Se algo não confere, o comando termina com código de saída diferente de zero e a mensagem:

```
package blocked, nothing was changed: <motivo>
```

Nada foi gravado: a instalação existente continua como estava. Corrija a causa e rode o mesmo comando de novo.

| Motivo | O que fazer |
|---|---|
| `manifest signature does not match the public key` | O manifesto foi alterado ou a chave é outra. Baixe de novo o pacote, o manifesto e a assinatura da mesma versão e confira a chave passada em `--public-key`. |
| `manifest signature cannot be read` / `public key cannot be read` | O arquivo `.sig` ou o da chave pública está ausente ou ilegível. Confira o caminho (`--public-key`, `manifest_public_key_file`) e se o `.sig` está ao lado do manifesto. |
| `manifest signature is not a base64 Ed25519 signature` / `public key is not a base64 Ed25519 public key` | O arquivo está malformado (deve ter uma linha em base64 padrão, até 1 KiB). Baixe de novo. |
| `digest does not match manifest: <caminho>` | O arquivo do pacote difere do manifesto, em geral por download incompleto ou alterado. Extraia de novo o pacote original. |
| `file not listed in manifest: <caminho>` | Sobrou um arquivo na pasta extraída. Extraia numa pasta nova e vazia. |
| `file listed in manifest is missing: <caminho>` | Falta um arquivo. Extraia de novo, sem apagar nada do pacote. |
| `unsafe path in manifest`, `path listed twice in manifest` | O manifesto traz caminho inseguro ou repetido. Não use o pacote. |
| `not a regular file: <caminho>` | Há link, junção ou outro tipo de entrada no pacote. Extraia de novo. |
| `package size limit exceeded at: <caminho>` | O pacote passa de `package_max_file_bytes` ou `package_max_total_bytes`, definidos em `defaults/launcher.toml`. `--installer-apply` e `--update` não aceitam `--config` e usam os padrões embutidos desse arquivo; o limite só muda numa nova versão do lançador. |
| `package folder cannot be read` / `package read failed` | A pasta passada em `--package` não existe ou não pode ser lida. Confira o caminho e as permissões. |

Sem `--manifest`, o manifesto padrão é o arquivo vizinho `<dir>.update.json`. Hoje nenhuma chave pública acompanha o lançador: sem `--public-key` (ou o arquivo de `manifest_public_key_file`), nenhum pacote passa.

Outra recusa possível é `installation folder refused, nothing was changed: ...`: a pasta de instalação não passou na conferência. Nesse caso, nada foi gravado.

## O diário `installer-apply.jsonl`

O diário é um arquivo só-anexo, privado da conta, dentro da pasta de instalação: no Windows, `%LOCALAPPDATA%\<install_dir_relative>\installer-apply.jsonl`. O nome vem da chave `apply_journal_file` de `defaults/installer.toml`.

Cada linha é um JSON:

```
{"schema_version":1,"step":"<id>","outcome":"<desfecho>","detail":<texto ou null>}
```

- `step`: o passo, como `install_folder`, `folder:<nome>`, `powershell_check`, `install_package` ou `shortcut:<local>:<nome>.lnk`.
- `outcome`: `done`, `already_done`, `skipped_needs_backup` ou `failed`.
- `detail`: em falha, o motivo (pode conter o caminho absoluto e texto do sistema); em atalho concluído, o recibo do arquivo; em `install_package`, a versão ativada.

Para ler, abra o arquivo em modo somente leitura. O resultado mais recente de cada passo vale: um passo que terminou `failed` depois de `done` volta a ficar pendente. Procure a última linha `failed` e leia o `detail`.

Não edite o diário. Se só a última linha estiver incompleta, sem a quebra de linha (o que uma gravação interrompida deixa), não mova o arquivo: ele guarda o histórico que o rollback usa e os recibos que a desinstalação usa. Rode de novo o `--installer-apply`: ele guarda o pedaço numa linha `cut_record` e retoma. `--update` e `--rollback-apply` também retomam; `--doctor` e a desinstalação recusam até lá.

Se uma linha completa estiver corrompida, tiver desfecho ou `schema_version` desconhecidos, ou o arquivo for de outra conta, o lançador recusa ler e anexar, sem alterar nada. Só nesse caso, para recomeçar do zero, mova o arquivo para outra pasta (todos os passos voltam a ficar pendentes); não o apague.

### Retomar depois de uma interrupção

Esta retomada idempotente só vale para `--installer-apply`. Rode de novo o mesmo comando, sempre com `--consent`:

```
ads-launcher --installer-apply --consent [--package <dir> ...]
```

O comando é idempotente: passo concluído é só conferido e sai `already_done`, sem linha nova; passo pendente ou cuja conferência falhou roda de novo. Para ver antes o que rodaria, use `--installer-apply --dry-run`. Em caso de parada entre a troca do ponteiro `current` e a linha do diário, a nova execução vê a versão já atual e registra `already_done` sem copiar de novo.

Casos que pedem ação manual:

- Diário de outro plano (tem como concluído um passo que o plano atual não tem): o comando recusa. Mova o arquivo para outro lugar.
- Atalho `.lnk` no disco sem registro no diário: é tratado como arquivo preexistente e recusado sem substituição, mesmo que aponte para o lançador. Se ele não for seu, mova-o para outra pasta e rode de novo.
- Pasta `versions/.<versão>.partial` de uma cópia interrompida: a próxima tentativa da mesma versão recusa enquanto ela existir. Faça backup e mova a pasta para fora da instalação; o instalador ainda não a remove sozinho.
- Diário em uso por outro processo: feche o outro processo e rode de novo.

Uma falha comum mantém a versão anterior como a atual, mas uma interrupção depois da troca do ponteiro `current` deixa a versão nova ativa sem registro no diário. Depois de uma parada, confira qual versão é a atual antes de presumir a anterior: a versão ativa pode já ser a atual, mesmo sem a linha do diário.

#### `--update`: não é idempotente

`--update` segue outro fluxo e não registra `already_done` ao ser repetido. Para ver antes o que faria, use `--update --dry-run --package <dir>` (o `--package` é obrigatório): ele faz as conferências de pacote e versão atual, só lê o diário e imprime `update: would_run (<atual> -> <nova>)`, sem gravar nada. A simulação não confere a pasta da versão nova: ela pode imprimir `would_run` e a aplicação recusar mesmo assim, com `version already installed without a pending activation` se `versions/<nova>` existe sem recibo final nem pendente, ou com `package differs from the installed version` se o recibo final `.<nova>.receipt` é de um pacote com outro conteúdo.

- Parada depois de trocar `current` e finalizar o recibo, antes da linha do diário: repetir `--update --consent --package <dir>` falha com `version <atual> is already current; nothing was changed`. A versão nova já está ativa, mas não consta do diário, e a conferência depois da troca não rodou. Para voltar, use `--rollback-apply` (seção Rollback): se for a primeira ativação dela, o comando grava a ativação que faltou e volta para a versão anterior; se ela já constava do diário, a primeira execução só grava a linha (`rollback: already_done (<atual>)`) e a segunda volta. Ele só recusa, com `current version <atual> is not in the installation journal; nothing was changed`, se a versão atual também não tiver recibo de instalação. Para ficar na versão nova e só registrar a ativação, rode `--installer-apply --consent --package <dir>` com o mesmo plano: ele vê a versão já atual e grava `already_done`. Não edite o diário nem mova o arquivo: isso apaga o histórico que o rollback usa.
- Falha ao renomear `.<nova>.pending` para `.<nova>.receipt`, depois de trocar `current`: o recibo continua pendente. O lançador volta sozinho para a versão anterior e termina com `update failed: <motivo>; rolled back to <anterior>`. Como o recibo final não existe, repetir `--update --consent --package <dir>` com o mesmo pacote é permitido: ele confere de novo a pasta publicada e retoma a mesma versão.
- Falha depois de trocar `current` com o recibo final já gravado (por exemplo, erro ao gravar o diário, ou `the new version failed the installed files check (check_timeout)` porque outro processo segurou um arquivo, ou `the new version failed the daemon readiness check (<motivo>)` porque o daemon da versão nova não respondeu no prazo, `check_timeout`, ou a conferência falhou, `check_rejected`; a linha `ads-launcher: daemon readiness check: <causa>` do stderr traz a causa): o lançador volta sozinho para a versão anterior e termina com `update failed: <motivo>; rolled back to <anterior>`. A pasta `versions/<nova>` e o recibo final `.<nova>.receipt` ficam no disco. Repetir `--update --consent --package <dir>` com o mesmo pacote confere a pasta e a ativa de novo, sem copiar. Se a repetição falhar com `version differs from its install receipt`, os arquivos instalados mudaram: com esse recibo final presente, use um pacote de outra versão; não apague a pasta.
- Se a volta automática também falhar (por exemplo, porque outro processo segurou um arquivo até o fim do prazo dela), a mensagem traz `rollback to <anterior> failed`: a versão atual não é a anterior. Não repita `--update`: leia o diário e, se for preciso voltar, use a seção Rollback.

## Rollback

O rollback volta o ponteiro `current` para a versão anterior registrada no diário. Não cria, altera nem remove nenhuma pasta de versão.

1. Simule, sem consentimento e sem gravar nada:

   ```
   ads-launcher --rollback-apply --dry-run
   ```

   Saída esperada: `rollback: would_run (<atual> -> <anterior>)`.

2. Se a troca listada é a esperada, aplique:

   ```
   ads-launcher --rollback-apply --consent
   ```

   Saída esperada: `rollback: done (<atual> -> <anterior>)`.

Antes de trocar, o comando confere que a pasta da versão anterior existe, é privada da conta e bate com o recibo final; qualquer divergência recusa sem alterar nada. A versão atual não precisa estar íntegra: basta que `current` a nomeie e que ela conste do diário, mesmo que a pasta ou o recibo dela tenha sumido ou esteja danificado. Fora do diário, como depois de uma atualização interrompida, ela precisa ter recibo. Sem instalação, sem versão atual ou sem versão anterior no diário, o comando sai com erro. Um segundo rollback volta à versão que o primeiro deixou. Sem `--consent` nem `--dry-run`, o comando recusa e não lê nada.

## Revisão antes de compartilhar trechos do diário

O diário e a saída dos comandos ficam só na máquina do usuário; nada é enviado sozinho, e a telemetria de erro é opt-in. Ao colar um trecho numa issue ou pedido de ajuda:

- Revise os caminhos locais. Mensagens de falha e recibos de atalho podem conter o caminho absoluto, com o nome da conta do sistema; troque a parte pessoal por um marcador como `<usuario>`.
- Não inclua credenciais, tokens, chaves nem variáveis de ambiente. O diário não guarda segredos, mas confira mesmo assim o que for colado, inclusive o texto do sistema em `detail`.
- Compartilhe só as linhas necessárias: o passo que falhou, o `outcome` e o `detail` já limpo, e a mensagem completa de `package blocked`.
- Nunca compartilhe o conteúdo de pastas de perfil de conta, nem arquivos de login de qualquer ferramenta.
