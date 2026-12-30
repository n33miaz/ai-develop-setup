# Caixa de entrada do dono

Lista de ações que só o dono pode fazer (aprovar um pedido de administrador, entrar numa conta, ligar um equipamento). Um único programa, `tools/inbox.py`, grava o armazenamento JSON e o arquivo markdown renderizado dele; scripts e agentes usam os comandos e nunca escrevem nos arquivos. Não guarde segredos no texto dos itens: os dois arquivos são texto puro.

## Comandos

`python tools/inbox.py` com `add TEXT [--priority P] [--due AAAA-MM-DD] [--check-path PATH [--check-pattern REGEX] | --check-pr-merged DONO/REPO#N | --check-issue-closed DONO/REPO#N | --check-label DONO/REPO#N RÓTULO | --check-milestone-closed DONO/REPO#N | --check-registry-key CHAVE --check-registry-value NOME [--check-registry-data DADO] | --check-feature NOME]`, `done ID`, `drop ID`, `list [--all] [--json]`, `render`, `check`, `handoff`, `notify`, `scheduled` ou `schedule register|remove [--dry-run|--yes]`.

`--config`, `--store`, `--markdown` e `--lock` vêm antes do comando. `add`, `done`, `drop`, `render` e `check` importam primeiro as edições do arquivo e depois o renderizam; `list` considera as edições sem gravar o armazenamento nem o markdown. `check` fecha os itens cuja condição passou (ver [Condições](#condições)). Código de saída: 0 ok, 1 recusa ou falha, 2 erro de uso.

## Condições

Cada item aceita no máximo uma. Todas são avaliadas fora da trava.

| Opção de `add` | O item fecha quando |
|---|---|
| `--check-path PATH` | O caminho existe. |
| `--check-path PATH --check-pattern REGEX` | O arquivo contém a expressão regular. |
| `--check-pr-merged DONO/REPO#N` | O pull request foi juntado (fechado sem junção não conta). |
| `--check-issue-closed DONO/REPO#N` | A issue está fechada, qualquer que seja o motivo. |
| `--check-label DONO/REPO#N RÓTULO` | A issue ou o pull request tem o rótulo (sem diferenciar maiúsculas). |
| `--check-milestone-closed DONO/REPO#N` | O milestone de número `N` (o da URL) está fechado. |
| `--check-registry-key CHAVE --check-registry-value NOME` | O valor existe no registro do Windows. |
| o mesmo, com `--check-registry-data DADO` | O valor é igual a `DADO`. |
| `--check-feature NOME` | O recurso opcional do Windows está habilitado. |

- As condições do GitHub consultam `github.com` pelo `gh` (`gh api`, só leitura), com argumentos fixos, sem shell, sem janela e com limite de `check.gh_timeout_seconds` por chamada. Repositório e número são validados antes de cada chamada. O login é o do próprio `gh`; a ferramenta não lê credenciais.
- `gh` ausente, sem login, lento demais ou com resposta inesperada (inclusive um número de pull request numa condição de issue): o item continua aberto, `check` e `scheduled` dizem o motivo na saída de erro e saem com código 1. Os demais itens são avaliados normalmente.
- As chamadas são em série. Muitas condições com a rede parada podem passar de `schedule.time_limit_minutes`, e então a execução agendada é encerrada sem fechar nada.
- Uma versão anterior desta ferramenta recusa um armazenamento que tenha um tipo de condição que ela não conhece, mesmo em itens já fechados, sem gravar nada.

Registro e recursos opcionais são só leitura, nunca pedem elevação e só existem no Windows:

- `CHAVE` começa por `HKLM`, `HKCU`, `HKCR`, `HKU` ou `HKCC` (ou o nome longo), como em `HKCU\Software\Exemplo`. `NOME` vazio (`""`) é o valor padrão da chave. A visão lida é a de `check.registry_view`.
- Texto (`REG_SZ`, `REG_EXPAND_SZ` sem expandir variáveis) é comparado exatamente; `REG_DWORD` e `REG_QWORD`, como número, decimal ou `0x`. Outros tipos só permitem conferir a existência. Chave ou valor ausente é condição não cumprida.
- Chave e valor que casam com `check.denied_path_pattern` são recusados (isso inclui chaves com `auth` no nome). O valor lido não é gravado nem exibido; `DADO` fica em texto puro no armazenamento.
- `NOME` do recurso é o nome interno (por exemplo `Microsoft-Windows-Subsystem-Linux`), consultado na classe CIM `Win32_OptionalFeature` por um Windows PowerShell sem janela, com limite de `check.feature_timeout_seconds`.
- Quando não dá para avaliar (fora do Windows, acesso negado sem elevação, tipo não comparável, recurso desconhecido ou em estado indefinido, consulta com falha), o item continua aberto e `check` e `scheduled` dizem `state unknown` com o motivo, com código 1.

## Bloco para passagem de sessão

`handoff` imprime um resumo curto para incluir numa passagem de sessão: uma linha de contagens (abertos, vencidos, a vencer e por prioridade) e, abaixo dela, os itens da prioridade mais alta (a primeira de `items.priorities`), depois os vencidos e os que vencem em até `handoff.due_soon_days` dias, contando hoje.

```text
Owner inbox: 4 open, 1 overdue, 1 due soon; urgent 1, normal 3
- #3 urgent: Approve the prompt
- #1 normal, overdue 2030-01-28: Renew the certificate
- #4 normal, due 2030-02-01: Plug in the backup disk
```

- Nunca passa de `handoff.max_lines` linhas; se algum item ficar de fora, a primeira linha diz `listing N of M`.
- O texto dos itens é dado: caracteres de controle e de formatação invisível saem, e cada linha é cortada em `handoff.max_line_chars` caracteres.
- Só lê: considera as edições do arquivo sem gravar o armazenamento nem o markdown, e a trava cobre apenas a leitura dos dois.
- Se a caixa ou a configuração faltar, estiver ilegível, corrompida ou travada além de `sync.lock_timeout_seconds`, a saída padrão fica vazia, o motivo sai em uma linha na saída de erro e o código é 0. Erro de uso continua sendo 2.

## Notificação diária

`notify` mostra no máximo uma notificação do Windows por dia, com as contagens no título e os primeiros `notify.max_items` itens. Com `notify.toast = "urgent"` só conta a prioridade mais alta (a primeira de `items.priorities`); com `"all"`, qualquer item aberto; com `"off"`, nada é enviado. Antes de `notify.earliest_hour` (hora local) nada é enviado.

- `notify` não cria tarefa agendada; para rodar sozinho, veja [Tarefa agendada](#tarefa-agendada).
- O dia em que o envio foi feito fica em `<armazenamento>.notified`, gravado por troca atômica só depois que o envio deu certo; `<armazenamento>.notify-lock` impede dois envios simultâneos. O armazenamento e o markdown não são alterados. Se o registro não puder ser gravado antes do envio, nada é enviado; se a gravação falhar depois do envio, a saída de erro diz que a notificação saiu e que uma execução seguinte pode repeti-la (código 1).
- O envio usa um processo filho do Windows PowerShell 5.1, sem janela de console e com um ambiente mínimo. A notificação aparece em nome de "Windows PowerShell".
- O texto dos itens é dado: vai como JSON pela entrada padrão, nunca dentro do script; caracteres de controle e de formatação invisível saem, e cada linha é cortada em `notify.max_text_chars` caracteres.
- Caixa ausente ou corrompida, configuração inválida, notificações desligadas no Windows ou falha no envio: uma linha na saída de erro, código 1, e o dia continua livre para nova tentativa.
- Sem nada a enviar, a saída padrão diz o motivo e o código é 0. Fora do Windows o comando não faz nada e avisa.

Limites em [Notificação da caixa de entrada perdida ou repetida](risks.md#notificação-da-caixa-de-entrada-perdida-ou-repetida).

## Tarefa agendada

Opcional e só no Windows: nenhum outro comando cria tarefa. `scheduled` roda `check` e depois `notify` (a falha de um não impede o outro; sem caixa criada, não faz nada). `schedule register` registra essa execução a cada `schedule.interval_minutes` minutos, para o usuário atual, sem privilégio elevado e sem janela (`pythonw.exe`).

```text
python tools/inbox.py schedule register          # mostra a definição e o comando; não muda nada (igual a --dry-run)
python tools/inbox.py schedule register --yes    # aplica
python tools/inbox.py schedule remove --yes      # remove; sem --yes, só mostra
```

- `--config`, `--store`, `--markdown` e `--lock` passados ao registrar vão para a tarefa com caminho absoluto. A tarefa aponta para este clone e este Python: se um deles mudar de lugar, registre de novo.
- Uma tarefa de mesmo nome que não rode `inbox.py` nunca é trocada nem removida. Antes de trocar ou remover a própria, a definição anterior é salva como `scheduled-task-<data>.xml` na pasta do armazenamento.
- A execução não mostra saída: a falha aparece como "Último resultado" 1 no Agendador de Tarefas. Para ver o motivo, rode `python tools/inbox.py scheduled` num terminal.

## O que o dono pode fazer no arquivo

Uma linha de item: `- [ ] !urgent Approve the prompt due:2030-01-31 <!-- inbox:3 -->`.

| Edição | Efeito na próxima sincronização |
|---|---|
| Marcar `[x]` | Item concluído. |
| Apagar a linha | Item descartado (continua no armazenamento). |
| Mudar texto, `!prioridade` ou `due:` | Item atualizado. |
| Escrever uma linha nova | Vira um item; com `[x]`, já concluído. |
| Desfazer no editor uma marcação ou exclusão própria | Item reaberto. |

O arquivo só tem itens abertos. Cada linha não vazia, fora o cabeçalho, é um item: títulos, separadores e sublinhas escritos à mão também viram itens, e linhas em branco e recuos não são preservados. Antes de apontar a ferramenta para um arquivo que já existe, faça uma cópia dele.

## Proteções

- Mais linhas sumidas de uma vez que `sync.max_removed_lines`: nada é descartado e as linhas voltam.
- Arquivo ausente, vazio ou sem o cabeçalho com revisão: nada é descartado.
- A revisão no cabeçalho identifica uma cópia antiga salva por um editor: itens mais novos que ela não são descartados.
- Armazenamento inválido ou arquivo fora de UTF-8: erro, sem gravar nada.
- Gravações por arquivo temporário e troca atômica, sob trava do sistema operacional, liberada se o processo morrer. Se o arquivo muda durante a renderização, ela é refeita. Resta uma janela mínima entre a última conferência e a troca, porque o editor não participa da trava. Dono, teto e plano B em [Salvamento do editor perdido na lista do dono](risks.md#salvamento-do-editor-perdido-na-lista-do-dono).
- `--check-path` recusa caminhos que casam com `check.denied_path_pattern` (arquivos com cara de credencial), com ou sem padrão, e nunca os confere; o conteúdo lido é limitado a `check.max_file_bytes`, que precisa ser um inteiro positivo.

## Contagens no painel

Todo comando, menos `list`, `handoff`, `notify` e `schedule`, grava ao lado do armazenamento o arquivo `<armazenamento>.counts` ([`record.inbox-counts:1`](../contracts/README.md)): total em aberto, contagens por prioridade, vencidos, a vencer e por idade (hoje, até `counts.recent_days` dias, mais antigo, sem data). Leva só números e nomes de prioridade, nunca o texto dos itens. Se a caixa não puder ser lida ou não existir mais, o arquivo é removido. Um arquivo nesse caminho que não seja de contagens (o armazenamento de outra caixa, por exemplo) não é substituído nem removido. Uma edição feita à mão no markdown entra nas contagens no próximo comando; a [tarefa agendada](#tarefa-agendada) as mantém em dia sem uso manual.

O daemon só lê esse arquivo, pelo comando `inbox.get`, e o painel mostra as contagens acima de uso, fila e aprovações. Sem arquivo, com arquivo fora do contrato, com totais que não batem ou com contagem mais antiga que `inbox_counts_max_age_minutes` ([`defaults/daemon.toml`](../defaults/daemon.toml)), a tela mostra indisponível. Se o armazenamento mudar de lugar, ajuste `inbox_counts_file` no mesmo arquivo.

## Parâmetros

Padrões em [`defaults/inbox.toml`](../defaults/inbox.toml); use `--config` para outro arquivo. Chave de `handoff`, `counts`, `notify`, `schedule` ou `check` ausente nele usa o padrão.

| Chave | Padrão | Para quê |
|---|---|---|
| `paths.store`, `paths.markdown`, `paths.lock` | em `~/.ai-develop-setup/inbox/` | Onde ficam o armazenamento, a lista e a trava. |
| `markdown.title` | `Owner tasks` | Título do arquivo. |
| `items.priorities` | `urgent`, `high`, `normal`, `low`, `waiting` | Prioridades aceitas, na ordem de exibição. |
| `items.default_priority` | `normal` | Prioridade sem `!`. |
| `sync.max_removed_lines` | 3 | Teto de exclusões importadas por vez. |
| `sync.lock_timeout_seconds` | 10 | Espera pela trava. |
| `sync.write_attempts` | 5 | Tentativas de troca e de renderização. |
| `handoff.max_lines` | 8 | Máximo de linhas do bloco de passagem, com a de contagens; de 1 a 8. |
| `handoff.max_line_chars` | 160 | Máximo de caracteres por linha do bloco; pelo menos 20. |
| `handoff.due_soon_days` | 3 | Dias à frente em que um item conta como a vencer, de 0 (só hoje) a 1000000. |
| `counts.recent_days` | 7 | Idade, em dias, até a qual um item aparece como recente no painel; de 1 a 3650. |
| `notify.toast` | `urgent` | O que gera a notificação diária: `off`, `urgent` ou `all`. |
| `notify.earliest_hour` | 9 | Primeira hora do dia (0 a 23, hora local) em que ela pode sair. |
| `notify.max_items` | 3 | Itens listados na notificação; de 1 a 4. |
| `notify.max_text_chars` | 120 | Máximo de caracteres por linha da notificação; de 20 a 160. |
| `notify.timeout_seconds` | 30 | Espera pelo processo de envio; de 1 a 300. |
| `schedule.task_name` | `ai-develop-setup inbox` | Nome da tarefa agendada. |
| `schedule.interval_minutes` | 60 | Intervalo entre execuções; de 1 a 1439. |
| `schedule.time_limit_minutes` | 10 | Duração máxima de uma execução antes de o Windows encerrá-la; de 1 a 1439. |
| `check.max_file_bytes` | 1048576 | Bytes lidos numa condição de conteúdo. |
| `check.denied_path_pattern` | ver o TOML | Caminhos e valores de registro que a condição nunca lê. |
| `check.gh_command` | `["gh"]` | Programa do GitHub CLI e argumentos que vêm antes dos fixos; arquivos `.bat` e `.cmd` são recusados. |
| `check.gh_timeout_seconds` | 20 | Espera por cada consulta ao GitHub; de 1 a 120. |
| `check.registry_view` | `64` | Visão do registro lida: `64` ou `32`. |
| `check.feature_timeout_seconds` | 30 | Espera por cada consulta de recurso opcional; de 1 a 300. |
