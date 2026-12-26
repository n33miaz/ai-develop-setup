# ads-adapter-memory-import

Adapta registros de outro gravador ao formato da memória ([`ads-memory`](../../memory/README.md)). Estado: `Source::open` abre o banco de origem, `plan` conta o que entraria e `records` entrega os registros em páginas, como `Store::write` os recebe; não abre o armazenamento, não grava e não tem comando.

## Origem

O motor público [`akitaonrails/ai-memory`](https://github.com/akitaonrails/ai-memory), de licença MIT. Esquema conferido nas migrações da versão 3.8.2 (commit `2e26980f`), lidas em 25/12/2026; nenhum código foi copiado. São lidas as tabelas `workspaces`, `projects`, `sessions` e `observations`, e a versão em `refinery_schema_history`. As páginas não são importadas. A data do registro é a do evento (`created_at`, em microssegundos), por isso `sessions.started_at` não é lida.

`Settings` tem dois parâmetros: `versions`, as versões de esquema aceitas (`1..=129`, todas com as colunas lidas), e `page_rows`, as linhas lidas por vez (`500`). O arquivo deve ser uma cópia que nenhum programa usa. Ele é aberto só para leitura e como imutável, sem trava nem arquivo ao lado. São recusados: `-wal` ou `-journal` ao lado, mesmo vazio; arquivo sem as tabelas ou colunas lidas; versão fora de `versions`; dano achado por `PRAGMA quick_check` nas quatro tabelas. Se o log ficou para trás na cópia, a falta não é percebida: feche o gravador de origem antes de copiar. No Windows, a cópia fica numa unidade com letra.

## O que entra

Cada evento é contado uma vez, pelo primeiro motivo desta ordem:

| Motivo | Quando |
|---|---|
| `Unreadable` | Identificador, sessão, ferramenta, data, pasta ou texto inválido, ou ausente (a pasta pode faltar). |
| `KindUnknown` | Tipo sem par neste gravador, como `pre-tool-use`: o uso da ferramenta já entra no fim. |
| `KindOff` | Tipo fora de `capture.events`. |
| Os demais | [Decisão de captura](../../../docs/memory-layers.md#decisão-de-captura) do núcleo, sobre a pasta da sessão, o título e o corpo; depois, a mesma decisão sobre a pasta do projeto do evento (`projects.repo_path`), se preenchida. |

- Depois vem `MemoryEvent::clean`, com a troca de segredos **sempre** ligada, mesmo com `capture.redact = false`: para algumas sessões, é o único filtro. Com `capture.assistant = false`, o evento `stop` entra sem título e sem corpo.
- Com `import.without_folder = "keep"`, o evento sem pasta entra se a política aceitar a pasta do projeto e o texto não citar uma pasta de `work_folders`.
- O registro guarda a pasta da sessão e os identificadores da origem, em hexadecimal, com o prefixo `import-`.
- A pasta do projeto é a raiz do repositório e fica vazia fora do git ou numa subpasta. Vazia ou preenchida, ela não prova onde o evento rodou: a origem pode registrar o evento no projeto da sessão, na gravação ou numa migração posterior. Um evento rodado fora dessas pastas só é notado se o texto citar o caminho. Se a pasta aceita da sessão fica dentro da do projeto, a do projeto só é comparada com `work_folders`; senão, vale a decisão inteira. O caminho do arquivo que a ferramenta usou (`observations.file_path`, a partir da versão 99, se a origem o grava) é comparado com `work_folders`: o absoluto, sozinho; o relativo, juntado à pasta do projeto, à da sessão e a cada pasta acima desta, ou à raiz `/` se não há nenhuma. Se uma dessas pastas tem unidade (`D:/`, `/d/`, `/mnt/d/`, `/mnt/host/d/` ou `/cygdrive/d/`), o absoluto que começa em barra também é juntado a ela e às mesmas pastas; qualquer recusa vale. A origem não diz qual delas é a raiz do repositório, então um evento pode ficar de fora sem precisar. A origem grava em minúsculas a pasta de projeto do Windows: com `isolation.case_sensitive = true`, escreva também assim as pastas das listas.
- `post-tool-use` é `failure` quando o cabeçalho do corpo (começa em `tool_family: ` e vai até a primeira linha `---`, ou até o fim) termina em `outcome: error`; sem esse cabeçalho, é `tool`.
- A origem corta textos longos: deixa `…` no fim ou `...[truncated N bytes]...` entre as duas pontas. O corpo perde a palavra que toca cada corte e, se um segredo ainda estava aberto no corte ou podia começar ali (depois do separador, da aspa que o abre ou de uma opção como `--password`; no nome ou logo depois dele, se o separador vem após o corte; ou em parte da palavra `Bearer`, `Digest` e outras de um cabeçalho), o resto da primeira linha depois dele, mesmo que não seja segredo; as linhas seguintes ficam; um campo inteiro depois do corte, com as duas aspas, só tem o valor trocado, e o texto que o segue fica; se o corte levou também o separador, um nome sozinho, como `password` ou `Cookie`, pode ser o fim de uma frase, e só sai a palavra que toca o corte; um `…` final escrito pelo usuário conta como corte. Os segredos são trocados antes e depois disso, e uma chave privada sem a primeira ou sem a última linha é secreta até o corte; sem as duas, não é reconhecida e entra como texto. Entre dois cortes, um texto cuja última linha é o começo da linha final de uma chave, mesmo um só hífen, conta como chave, também depois de um prefixo sem letra, número nem `|` (recuo, `+`, `> `). O título cortado perde sempre a última palavra, mesmo que o corpo a traga inteira. O evento fica de fora, como `CitesWorkFolder`, se o pedaço ao lado de um corte é o começo ou o fim do caminho de uma pasta de `work_folders`, mesmo de uma letra só ou escrito com escapes (um caminho longo, com escapes de mais de dois níveis, pode passar); `drop_mentions = false` desliga também isso.

## Plano

As contagens são por projeto: por ferramenta e mês (UTC) para o que entraria, por motivo para o que fica de fora. O total lido vem de uma contagem separada; uma diferença é o erro `CountMismatch`. Só aparecem nomes de espaço e de projeto, e um nome que é caminho ou que cita uma pasta de `work_folders` vira `None`, mesmo com `drop_mentions = false`. `Debug` e as mensagens de erro não trazem nome, pasta nem texto.
