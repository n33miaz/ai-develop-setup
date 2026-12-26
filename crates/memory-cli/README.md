# ads-memory-cli

Linha de comando da memória: o binário `ads-memory`, sobre a biblioteca [`ads-memory`](../memory/README.md).

Estado: `main` distribui todos os comandos; `hook`, `search`, `export` e `delete` têm comportamento.

| Comando | Trabalho | Hoje |
|---|---|---|
| `hook` | Recebe um evento da ferramenta (`--tool claude` ou `codex`). | Implementado e testado; o cofre só existe no Windows, e nos outros sistemas o evento aceito é contado e descartado. |
| `spool` | Leva ao banco os eventos que o `hook` deixou em espera. | Avisa e sai com 2. |
| `hooks-print` | Mostra a configuração dos ganchos para o dono colar; nunca a instala. | Avisa e sai com 2. |
| `search`, `export`, `delete` | Comandos do dono, um módulo cada em `src/commands`. | Implementados e testados ([abaixo](#comandos-do-dono)); sem cofre, saem com 3. |
| `prune`, `backup`, `restore`, `health`, `import` | Comandos do dono, no mesmo lugar. | Avisam e saem com 2. |

O `hook` lê até 8 MiB, decide pela [política](../../docs/memory-layers.md#decisão-de-captura), troca segredos, corta, decide de novo sobre o texto que ficou e só então cria a chave ou grava. Tudo fica na pasta privada do usuário (`%LOCALAPPDATA%\ads` no Windows):

- `memory-layers.toml`: valores do usuário sobre os padrões, opcional; só as chaves que mudam.
- `memory-spool/`: eventos cifrados que acharam o banco ocupado; cada `hook` seguinte que grava um evento consulta de novo a política e guarda até 8; o que ignora ou descarta o seu não mexe na fila. Cada arquivo, mesmo vazio, conta em blocos de 4 KiB para `capture.spool_max_mib`. Um arquivo maior que o maior evento possível (8 MiB da entrada mais o envelope da cifra) não é lido inteiro: sai da fila e é contado como ilegível. Processos ao mesmo tempo podem passar desse teto em um evento cada. Só o arquivo com o nome que o `hook` dá a um evento (32 dígitos hexadecimais, com a terminação do temporário enquanto é escrito) é da fila: qualquer outro ocupa espaço no teto, mas não é contado como evento nem removido.
- `memory-drops`: contador de eventos perdidos por motivo, sem conteúdo.

A chave é criada no cofre no primeiro evento, só enquanto não existe nenhum banco nem evento em espera. Sem cofre, o evento é descartado.

`hook` sai com 0 em silêncio até quando o código dele entra em pânico, para nunca atrapalhar a sessão da ferramenta. Há um só aviso, de uma linha na saída de erro e também com 0: a pasta privada existe, mas foi recusada (outra conta a alcança, por exemplo), e por isso nada é gravado nem contado. Comando ausente ou desconhecido mostra o uso na saída de erro, sem repetir o que foi digitado, e sai com 2.

### Latência do `hook`

Windows 11, i7-12650H, 26/12/2026, compilação `--release`, 200 inícios com 50 000 eventos já gravados, em duas execuções:

| Processo | p50 | p95 |
|---|---|---|
| `hook` | 58 e 63 ms | 281 e 166 ms |
| vazio | 19 e 21 ms | 121 e 122 ms |

O p95 varia bastante entre execuções numa máquina em uso. O processo medido é o do teste, que chama o mesmo código do `hook` com uma entrada de teste do cofre. Para repetir: `cargo test --release -p ads-memory-cli --test hook_latency`; o CI falha se o p95 passar de 1000 ms (`ADS_HOOK_LATENCY_P95_MS`).

## Comandos do dono

Funcionam com o daemon parado e com o gravador desligado, e leem a mesma política do `hook`. Os exemplos vêm de um armazenamento sintético.

```
$ ads-memory search login --limit 1
2026-01-15T08:00:00.101Z  claude  session-1  C:/dev/app
    fix the login test

Stopped at the result limit: events before 2026-01-15T08:00:00.101Z were not examined.
To continue, repeat the search with --after +7b+22time_ms+22:1768464000101+2c...

$ ads-memory export --to D:\exports\app.jsonl --folder C:/dev/app
2 events written, 0 left out because of the isolated folders.
The file is not encrypted: whoever reads it reads the prompts, commands and folders.

$ ads-memory delete --session session-1
2 events would be deleted. Nothing was deleted yet.
To delete exactly these, repeat the command with --confirm df20f261f51e3bbb
Older backup copies still have these events until they rotate out.
```

- `search` para em `search.time_limit_ms` ou `search.limit`; `--time-limit-ms` (até 60000) e `--limit` valem por uma chamada. Uma busca inteira em 400 mil eventos leva de 11 a 15 s, mais que o padrão de 3 s.
- `export` só grava arquivo novo, em caminho absoluto, numa pasta que existe e é só do usuário. Recusa a pasta privada da memória e as que estão dentro dela, como a fila de espera.
- `delete` recebe `--session`, `--folder` (sem as subpastas) ou `--from` com `--until`. Antes de contar, guarda os eventos em espera; se algum não entra, recusa. Quando a causa é uma entrada que nunca vai abrir (com o nome de um evento, uma subpasta ou um arquivo que outra conta alcança), a recusa mostra o caminho da pasta de espera, para o dono corrigir; nada ali é removido. Os que a política de agora não aceita, ou que não abrem, são descartados, e toda resposta depois disso diz quantos (`waiting_dropped`). Com o gravador desligado, nenhum evento em espera é guardado nem descartado: a contagem funciona, e `--confirm` é recusado enquanto houver algum, porque ele poderia voltar; ligue o gravador e repita. Um código antigo não apaga nada.
- Os três dizem quantos eventos esperavam quando contaram e por isso podem não ter entrado na resposta (`waiting`; `null` se não der para contar). Sem banco e sem essa contagem, nenhum cria um.
- `--from` inclui a data e `--until` não; valem `2026-01-15` (meia-noite UTC) e RFC 3339, com até 9 dígitos na fração do segundo. Os eventos têm milissegundos inteiros: um limite entre dois deles vale a partir do seguinte.
- `--json` troca o texto por um objeto numa linha, com `version` (hoje 1) e `command`. Erros continuam em texto, na saída de erro, menos no `delete` depois de tratar os eventos em espera: a recusa também é um objeto na saída padrão, com `error`.
- Saídas: 0, feito, mesmo sem resultado; 1, recusado (código que não confere, destino não aceito, evento ainda em espera); 2, argumento errado; 3, nada gravado ainda, ou armazenamento, cofre ou política que não dá para usar.
