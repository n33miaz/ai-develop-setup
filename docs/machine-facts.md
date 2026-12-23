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

## Conferência de scripts para o humano

`tools/check_script.py <arquivo.ps1>` confere, dentro do Windows PowerShell 5.1 e com o PATH do registro, um script que vai ser entregue ao humano:

```
python tools/check_script.py <arquivo.ps1>
python tools/check_script.py <arquivo.ps1> --run
```

| Código | O que reprova |
|---|---|
| `parse-error` | Erro de sintaxe na 5.1, como `&&` e `||`. |
| `command-not-found` | Comando que não resolve com o PATH do registro. Funções do próprio script não contam. |
| `parameter-missing` | Parâmetro que o cmdlet não tem na 5.1, como `-AsHashtable`. |
| `parameter-value-invalid` | Valor fora do enum ou do `ValidateSet`, como `-Encoding utf8NoBOM`. |
| `non-ascii-no-bom` | Texto fora do ASCII sem BOM, que a 5.1 lê como ANSI. |
| `avoid-command` | Comando da lista `script_check.avoid_commands` (padrão `Read-Host`). |
| `relative-path` | Caminho `.\x` ou `..\x`, que segue a pasta do console; use `$PSScriptRoot`. |
| `requires-admin` | `#Requires -RunAsAdministrator`. |

Cada achado sai como `arquivo:linha: código: mensagem` e o código de saída é 1. Script limpo imprime `clean` e a linha única a entregar (`powershell.exe -NoProfile -ExecutionPolicy Bypass -File "<arquivo>"`). `--run` executa essa linha com o PATH do registro e a pasta do script; use só em script que apenas lê. Sem a 5.1 disponível o código de saída é 2 e nada é considerado conferido.

| Chave | Padrão | Opção | Efeito |
|---|---|---|---|
| `script_check.powershell` | `powershell.exe` | `--powershell` | Executável da 5.1. |
| `script_check.timeout_seconds` | 60 | `--timeout` | Limite de cada execução. |
| `script_check.avoid_commands` | `["Read-Host"]` | | Comandos que reprovam o script. |

## Ainda não coberto

A injeção da ficha pelo lançador e a guarda de segredo pela área de transferência ([#905](https://github.com/n33miaz/ai-develop-setup/issues/905)).
