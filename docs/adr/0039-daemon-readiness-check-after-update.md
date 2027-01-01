# 0039. Daemon readiness check after an update

Status: aceita em 01/01/2027. Detalha a consulta de saúde depois da troca da [ADR 0015](0015-ci-built-artifact-with-verified-self-update.md). Ainda não implementado: a conferência do commit esperado, pedida pela ADR 0015 (ver "Decisão").

## Contexto

Depois de trocar o ponteiro `current`, `--update` conferia só os arquivos da versão nova contra o recibo. Um daemon assinado que não inicia terminava em `update: done`, e a volta era manual. A ADR 0015 pede que o lançador espere a resposta de saúde da versão nova por 60 segundos e volte sozinho se ela não vier.

## Decisão

1. **Ordem.** A conferência roda depois da troca do ponteiro e da conferência dos arquivos. Assim só são iniciados arquivos iguais aos do pacote assinado, e a falha usa a volta automática e o diário que já existem.
2. **O que conta como saudável.** O lançador inicia o host de terminal, o daemon e a casca de `versions/<nova>`, por caminho absoluto, com o mesmo supervisor de `--check-ready`. A casca roda sem janela: recebe porta e token pelo canal privado, autentica no daemon e termina com sucesso. Todos os processos são encerrados antes de o comando seguir.
3. **Resultado.** Resposta autenticada dentro do prazo: a versão fica (`update: done`), mesmo que o encerramento dos processos da conferência termine depois do prazo. Prazo esgotado (`check_timeout`), daemon que não para de cair, sonda recusada, programa ausente, erro do próprio lançador ao preparar a conferência ou Ctrl+C (`check_rejected`): volta à versão anterior, com a causa no stderr. O que está fora da versão não a reprova nem conta como queda: com um arquivo ou programa segurado por outro processo, ou com o host de terminal ainda sem responder, a conferência tenta de novo até o prazo, e uma resposta lenta da casca só termina no prazo. O daemon avisa que o host não respondeu saindo com o código 75; se o próprio host não para de cair, essas saídas voltam a contar. A falha da sonda só é recusa se o daemon continuar rodando por mais 1 segundo: um daemon que está terminando fecha o canal antes de sair, e então vale o código de saída dele. Sessão elevada é recusada antes da troca do ponteiro.
4. **Parâmetros.** `timeout_ms` (60000) e `poll_ms` (100) de `defaults/readiness.toml`. O intervalo entre reinícios do daemon e o teto de quedas vêm de `defaults/launcher.toml`.
5. **Dados do usuário fechados.** O daemon recebe `--without-storage`: não abre o banco nem o cofre e não atende fila nem aprovações. Abrir o banco aplicaria a migração da versão nova antes de ela ser aceita, e a versão anterior poderia não conseguir mais abri-lo.
6. **Isolamento.** A conferência usa uma pasta de controle própria e um canal de host próprio, criados na pasta de instalação, fora de `versions/`, e apagados no fim. Nada é escrito na pasta da versão, e um host da versão anterior em uso não é tocado.

O commit esperado, também pedido pela ADR 0015, ainda não é conferido. O recibo e os caminhos absolutos provam que o programa que responde é o do pacote assinado, não que ele foi compilado do commit do manifesto: a resposta do daemon não informa o commit. A falta fica registrada em [riscos](../risks.md#atualização-ruim-instalada).

## Opções recusadas

- **Pasta de controle padrão.** Fica dentro da pasta da versão e quebraria o recibo.
- **Pasta temporária do sistema.** `%TEMP%` pode ser um caminho curto 8.3, que o daemon recusa.
- **Banco real do usuário.** Provaria mais, mas uma versão recusada já teria mudado o banco e iniciado tarefas da fila.
- **Conferir antes da troca.** Exigiria outro caminho de falha e de diário, sem ganho: a volta do ponteiro já é atômica.
- **`--check-ready` do lançador novo, como processo filho.** Se o prazo acabar, os netos podem ficar rodando.

## Consequências

- **Contrato entre versões.** A atualização preserva o lançador, então um lançador antigo confere um daemon e uma casca mais novos. As versões seguintes precisam continuar aceitando `--without-storage` no daemon e `--check-ready` na casca; sem isso, toda atualização volta. O daemon também precisa manter o código 75 para o host que não responde; sem ele, um host lento volta a contar como queda. Atualizar para um pacote anterior a esta decisão também termina em volta.
- Migração do banco, cofre e fila da versão nova não são exercitados pela conferência.
- Um computador lento ou uma varredura de antivírus acima do prazo causa uma volta desnecessária; repetir o `--update` ativa a mesma versão sem copiar de novo.
- Encerrar o lançador à força durante a conferência pode deixar o host de terminal da conferência rodando e a pasta `daemon-check-*` no disco. Enquanto essa pasta existir, a desinstalação preserva a pasta de instalação (`blocked`).
- Fora do Windows o daemon não é conferido, porque a sonda é a casca.
- `--installer-apply` e `--rollback-apply` continuam conferindo só os arquivos.

## Reversão

Retirar a chamada em `update_command.rs` volta à conferência só dos arquivos. Nenhum formato gravado muda.
