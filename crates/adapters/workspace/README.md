# ads-adapter-workspace

Lista e lê, sem seguir link, o espaço de trabalho que a [varredura do grafo](../../core/README.md) pede, e grava o grafo de uma pasta.

## Comando `ads-graph-export`

```
ads-graph-export <pasta> [--out <arquivo novo>] [--graph-policy <toml>] [--scan-policy <toml>] [--cli-profile <pasta absoluta>]...
```

Escreve um documento [`record.graph.v1`](../../../contracts/README.md) na saída padrão. Os caminhos do documento são relativos à pasta. O que pode ser listado ou lido é decidido pelo núcleo: arquivos e pastas com nome de segredo, pastas de login dos CLIs de IA e links ficam de fora.

| Opção | Padrão | Efeito |
|---|---|---|
| `--out` | saída padrão | Grava num arquivo novo; um caminho que já existe é recusado. |
| `--graph-policy` | [defaults/graph.toml](../../../defaults/graph.toml) | Tetos e pastas opacas. Substitui o arquivo padrão inteiro. |
| `--scan-policy` | [defaults/graph-scan.toml](../../../defaults/graph-scan.toml) | Limites da varredura. Substitui o arquivo padrão inteiro. |
| `--cli-profile` | nenhuma | Pasta de perfil de um CLI de IA, que fica de fora. Pode repetir. O comando não lê variáveis de ambiente para descobri-las. |

Uma pasta que é link, não existe ou não pode ser listada é recusada. Também é recusada, antes de qualquer consulta a ela, a pasta de um CLI de IA ou de um perfil configurado, ou dentro dela, tanto pelo caminho informado quanto pelo caminho resolvido; com `--cli-profile`, o mesmo vale para um caminho que não dá para comparar com os perfis (nome curto do Windows, por exemplo). Quando a varredura pula algo (segredo, item ilegível ou limite), as contagens saem na saída de erro; o que o grafo deixa de fora depois disso está em `omitted`, no próprio documento.

## Testes

`cargo test -p ads-adapter-workspace -j 2`
