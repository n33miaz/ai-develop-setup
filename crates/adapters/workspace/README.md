# ads-adapter-workspace

Lista e lê, sem seguir link, o espaço de trabalho que a [varredura do grafo](../../core/README.md) pede, e grava o grafo de uma pasta.

## Comando `ads-graph-export`

```
ads-graph-export <pasta> [--out <arquivo novo>] [--memory <pasta>] [--tasks <json>] [--graph-policy <toml>] [--scan-policy <toml>] [--cli-profile <pasta absoluta>]...
```

Escreve um documento [`record.graph.v1`](../../../contracts/README.md) na saída padrão. Os caminhos do documento são relativos à pasta. O que pode ser listado ou lido é decidido pelo núcleo: arquivos e pastas com nome de segredo, pastas de login dos CLIs de IA e links ficam de fora.

| Opção | Padrão | Efeito |
|---|---|---|
| `--out` | saída padrão | Grava num arquivo novo; um caminho que já existe é recusado. No Unix, só o dono lê o arquivo (modo `0600`); no Windows ele herda as permissões da pasta. |
| `--memory` | nenhuma | Pasta de páginas de memória de agente: cada arquivo de texto vira um nó `memory`, com os links entre páginas (Markdown ou `[[nome]]`, pelo nome do arquivo ou pelo `name` do cabeçalho). Não pode conter a pasta do grafo nem estar dentro dela, e passa pela mesma guarda: memória dentro da pasta de um CLI de IA fica de fora. |
| `--tasks` | nenhum | Arquivo com uma lista JSON de [`record.queue-task.v3`](../../../contracts/README.md): cada tarefa vira um nó `task`, datado pela criação. Do título saem só as referências (caminhos e nomes entre crases, pull requests e issues); o texto não entra no grafo. Nenhum comando do produto grava esse arquivo ainda. |
| `--graph-policy` | [defaults/graph.toml](../../../defaults/graph.toml) | Tetos e pastas opacas. Substitui o arquivo padrão inteiro. |
| `--scan-policy` | [defaults/graph-scan.toml](../../../defaults/graph-scan.toml) | Limites da varredura. Substitui o arquivo padrão inteiro. |
| `--cli-profile` | nenhuma | Pasta de perfil de um CLI de IA, que fica de fora. Pode repetir. O comando não lê variáveis de ambiente para descobri-las. |

Uma pasta que é link, não existe ou não pode ser listada é recusada.

A pasta e os arquivos de `--tasks`, `--graph-policy`, `--scan-policy` e `--out` passam pela mesma guarda, pelo caminho informado e pelo que os links resolvem. Ela recusa:

- a pasta de um CLI de IA ou de um perfil configurado, e o que há dentro dela, antes de qualquer consulta ao conteúdo;
- nome de credencial de CLI de IA ou de segredo, no próprio item ou em qualquer pasta acima dele. Os `extra_secret_markers` de `--scan-policy` valem para os outros caminhos;
- caminho com alguma parte que não pode ser consultada. A única exceção é o último nome de `--out`, que ainda não existe;
- com `--cli-profile`, caminho que não dá para comparar com os perfis (nome curto do Windows, por exemplo).

Os arquivos de tarefas e de política precisam ser arquivos comuns. Um perfil que existe mas não pode ser resolvido também é recusado.

Quando a varredura pula algo (segredo, item ilegível ou limite), as contagens saem na saída de erro; o que o grafo deixa de fora depois disso está em `omitted`, no próprio documento.

## Testes

`cargo test -p ads-adapter-workspace -j 2`
