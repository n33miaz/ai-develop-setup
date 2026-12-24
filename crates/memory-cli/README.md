# ads-memory-cli

Linha de comando da memória: o binário `ads-memory`, sobre a biblioteca [`ads-memory`](../memory/README.md).

Estado: esqueleto. `main` já distribui todos os comandos, mas nenhum tem comportamento.

| Comando | Trabalho | Hoje |
|---|---|---|
| `hook` | Recebe um evento da ferramenta. | Sai com 0, sem gravar nem escrever nada. |
| `spool` | Leva ao banco os eventos que o `hook` deixou em espera. | Avisa e sai com 2. |
| `hooks-print` | Mostra a configuração dos ganchos para o dono colar; nunca a instala. | Avisa e sai com 2. |
| `search`, `export`, `delete`, `prune`, `backup`, `restore`, `health`, `import` | Comandos do dono, um módulo cada em `src/commands`. | Avisam e saem com 2. |

`hook` sai com 0 em silêncio até quando o código dele entra em pânico, para nunca atrapalhar a sessão da ferramenta. Comando ausente ou desconhecido mostra o uso na saída de erro, sem repetir o que foi digitado, e sai com 2.
