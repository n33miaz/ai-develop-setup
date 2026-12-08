# Ficha da máquina

`tools/machine_facts.py` gera uma ficha curta a partir de conferências ao vivo, para quem vai escrever comandos de shell nesta máquina não precisar adivinhar. Rode no shell que o agente usa, porque o PATH desse processo é comparado com o que um console novo do humano recebe do registro do Windows:

```
python tools/machine_facts.py
python tools/machine_facts.py --out <arquivo>
```

## O que a ficha traz

- Versões do Windows PowerShell, do pwsh, do Git Bash e do Python, e a codificação que cada um escreve em um pipe. Os filhos rodam sem janela.
- Se o Git Bash reescreve argumentos `/x` passados a programas do Windows.
- Quais binários resolvem só no agente, só no console do humano, nos dois ou em nenhum, e quantas entradas do PATH só o agente tem. Aliases e funções do PowerShell não contam.
- Armadilhas conhecidas, cada uma com origem e data. Elas vêm da configuração, não são conferidas ao vivo.

Fora do Windows saem só bash, Python, a presença dos binários e as armadilhas marcadas para o sistema. Conferência que falha aparece como `unknown`.

A ficha não leva caminhos nem nome de usuário. Ela envelhece a cada instalação: gere de novo depois de instalar ou atualizar ferramentas.

## Parâmetros

Padrões em `defaults/machine-facts.toml`.

| Chave | Padrão | Opção de linha de comando | Efeito |
|---|---|---|---|
| `sheet.max_bytes` | 1600 | `--max-bytes` | Teto da ficha; o corte é por linha inteira e fica marcado. |
| `sheet.timeout_seconds` | 10 | `--timeout` | Limite de cada conferência. |
| `sheet.git_bash` | vazio | `--git-bash` | `bash.exe` a conferir; vazio procura ao lado do `git`. |
| `binaries.names` | lista no arquivo | `--binary` (repetível) | Binários comparados. |
| `traps` | lista no arquivo | | `os` (`windows`, `posix` ou `any`), `text`, `source`, `date`. |

`--config` troca o arquivo inteiro e `--out` grava em arquivo em vez da saída padrão.

## Ainda não coberto

A injeção da ficha pelo lançador, a conferência de scripts no shell do humano e a guarda de segredo pela área de transferência ([#905](https://github.com/n33miaz/ai-develop-setup/issues/905)).
