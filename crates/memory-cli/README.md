# ads-memory-cli

Linha de comando da memória: o binário `ads-memory`, sobre a biblioteca [`ads-memory`](../memory/README.md).

Estado: `main` distribui todos os comandos; só `hook` tem comportamento.

| Comando | Trabalho | Hoje |
|---|---|---|
| `hook` | Recebe um evento da ferramenta (`--tool claude` ou `codex`). | Implementado e testado; o cofre só existe no Windows, e nos outros sistemas o evento aceito é contado e descartado. |
| `spool` | Leva ao banco os eventos que o `hook` deixou em espera. | Avisa e sai com 2. |
| `hooks-print` | Mostra a configuração dos ganchos para o dono colar; nunca a instala. | Avisa e sai com 2. |
| `search`, `export`, `delete`, `prune`, `backup`, `restore`, `health`, `import` | Comandos do dono, um módulo cada em `src/commands`. | Avisam e saem com 2. |

O `hook` lê até 8 MiB, decide pela [política](../../docs/memory-layers.md#decisão-de-captura), troca segredos, corta e só então grava. Tudo fica na pasta privada do usuário (`%LOCALAPPDATA%\ads` no Windows):

- `memory-layers.toml`: valores do usuário sobre os padrões, opcional; só as chaves que mudam.
- `memory-spool/`: eventos cifrados que acharam o banco ocupado; cada `hook` seguinte consulta de novo a política e guarda até 8. Cada arquivo, mesmo vazio, conta em blocos de 4 KiB para `capture.spool_max_mib`. Processos ao mesmo tempo podem passar desse teto em um evento cada.
- `memory-drops`: contador de eventos perdidos por motivo, sem conteúdo.

A chave é criada no cofre no primeiro evento, só enquanto não existe nenhum banco nem evento em espera. Sem cofre, o evento é descartado.

`hook` sai com 0 em silêncio até quando o código dele entra em pânico, para nunca atrapalhar a sessão da ferramenta. Comando ausente ou desconhecido mostra o uso na saída de erro, sem repetir o que foi digitado, e sai com 2.
