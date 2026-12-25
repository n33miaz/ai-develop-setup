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

- Depois vem `MemoryEvent::clean`, com a troca de segredos **sempre** ligada, mesmo com `capture.redact = false`: para algumas sessões, é o único filtro.
- Com `capture.assistant = false`, o evento `stop` entra sem título e sem corpo.
- Com `import.without_folder = "keep"`, o evento sem pasta entra se a política aceitar a pasta do projeto e o texto não citar uma pasta de `work_folders`.
- O registro guarda a pasta da sessão. A do projeto é a raiz do repositório e fica vazia fora do git ou numa subpasta. Preenchida, prova a que projeto o evento pertence; vazia, um evento rodado fora da pasta da sessão só é notado se o texto citar o caminho. Com as duas vazias, não há como provar onde ele rodou. A origem grava em minúsculas a pasta de projeto do Windows: com `isolation.case_sensitive = true`, escreva também assim as pastas das listas.
- `post-tool-use` é `failure` quando o cabeçalho do corpo (começa em `tool_family: ` e vai até a primeira linha `---`, ou até o fim) termina em `outcome: error`; sem esse cabeçalho, é `tool`.
- O título cortado (termina em `…`) é refeito com a linha do corpo que ele começa, já sem segredos e no mesmo tamanho; sem essa linha, perde a última palavra.
- Os identificadores são os da origem, em hexadecimal, com o prefixo `import-`.

## Plano

As contagens são por projeto: por ferramenta e mês (UTC) para o que entraria, por motivo para o que fica de fora. O total lido vem de uma contagem separada; uma diferença é o erro `CountMismatch`. Só aparecem nomes de espaço e de projeto, e um nome que é caminho ou que cita uma pasta de `work_folders` vira `None`, mesmo com `drop_mentions = false`. `Debug` e as mensagens de erro não trazem nome, pasta nem texto.
