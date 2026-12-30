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
| `sheet.max_bytes` | 1600 | `--max-bytes` | Teto da ficha, de pelo menos 26 bytes, o tamanho da marca de corte; o corte é por linha inteira e fica marcado. |
| `sheet.timeout_seconds` | 10 | `--timeout` | Limite de cada conferência. |
| `sheet.git_bash` | vazio | `--git-bash` | `bash.exe` a conferir: nome ou caminho absoluto; vazio procura ao lado do `git`. |
| `binaries.names` | lista no arquivo | `--binary` (repetível) | Binários comparados. |
| `traps` | lista no arquivo | | `os` (`windows`, `posix` ou `any`), `text`, `source`, `date`: textos entre aspas, não vazios. |

`--config` lê os parâmetros de outro arquivo: chave ausente nele usa o padrão, e as armadilhas são só as dele. `--out` grava em arquivo em vez da saída padrão.

## Ficha no prompt

`compose` lê um prompt da entrada padrão e o devolve na saída com a ficha de um arquivo gerado por `--out`:

```
python tools/machine_facts.py compose --kind executor --sheet <arquivo> < <prompt>
python tools/machine_facts.py compose --kind coordination --sheet <arquivo> < <prompt>
```

- `executor` acrescenta a ficha inteira, limitada por `sheet.max_bytes` (ou `--max-bytes`) com corte por linha inteira.
- `coordination` acrescenta só uma linha que manda ler o arquivo. Essa linha leva o caminho como foi passado em `--sheet`.
- Arquivo ausente ou vazio não muda o prompt. Outra falha de leitura encerra com erro.

| Chave | Padrão | Efeito |
|---|---|---|
| `prompt.inject` | `true` | Com `false`, `compose` devolve o prompt sem mudança. Sem a chave vale `true`. |

O produto tem a mesma composição em [`ads_core::machine_facts`](../crates/core/src/machine_facts.rs), com as chaves `prompt.inject` e `sheet.max_bytes` deste arquivo. É uma função pura: quem chama lê a ficha, informa o caminho absoluto dela e entrega o texto. Os casos de [`machine-facts.json`](../crates/core/tests/golden/machine-facts.json) são o contrato das duas versões, e os testes de ambas os conferem.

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
| `relative-path` | Caminho que segue a pasta do console; use `$PSScriptRoot`. Vale para `.\x` e `..\x` em qualquer lugar e para um texto relativo (`dados.txt`, `.`) passado, por nome ou posição, a um parâmetro de `script_check.path_parameters`. |
| `requires-admin` | `#Requires -RunAsAdministrator`. |

Nos parâmetros de caminho ficam de fora: valores com variável, caminhos com unidade, esquema ou raiz (`C:\x`, `HKLM:\x`, `https://x`, `\\servidor\x`, `~\x`), `Join-Path` e `Split-Path`, nome de programa sem pasta em `Start-Process` e o que vem depois de um `Set-Location` ou `Push-Location` para `$PSScriptRoot`, na ordem do texto. Programas nativos não são conferidos.

Cada achado sai como `arquivo:linha: código: mensagem` e o código de saída é 1. Script limpo imprime `clean` e a linha única a entregar (`powershell.exe -NoProfile -ExecutionPolicy Bypass -File "<arquivo>"`). `--run` executa essa linha com o PATH do registro e a pasta do script; use só em script que apenas lê. Sem a 5.1 disponível o código de saída é 2 e nada é considerado conferido.

| Chave | Padrão | Opção | Efeito |
|---|---|---|---|
| `script_check.powershell` | `powershell.exe` | `--powershell` | Executável da 5.1: nome ou caminho absoluto. |
| `script_check.timeout_seconds` | 60 | `--timeout` | Limite de cada execução. |
| `script_check.avoid_commands` | `["Read-Host"]` | | Comandos que reprovam o script. |
| `script_check.path_parameters` | `["Path", "LiteralPath", "FilePath", "Destination", "OutFile", "InFile"]` | | Parâmetros em que um texto relativo sem `.\` reprova; lista vazia desliga essa parte. |

## Guarda de segredo pela área de transferência

`tools/store_secret.py` é rodado pelo humano, no Windows, depois de copiar o segredo. Ele confere o tamanho e o prefixo, envia o valor ao `gh secret set` pela entrada padrão e limpa a área de transferência, se ela ainda tiver a cópia lida. O Windows dá um número novo a cada cópia, em qualquer formato: a ferramenta guarda o número junto com o texto e só limpa se ele ainda for o mesmo, conferido enquanto ela segura a área de transferência, sem que outro programa possa mudá-la até a limpeza terminar. Uma cópia nova do mesmo texto fica como está. Se outro programa estiver com a área de transferência aberta, ela tenta de novo por cerca de um segundo; sem acesso, encerra com saída 1 e pede a limpeza à mão. O valor nunca é impresso nem passa por argumentos, ambiente ou arquivo.

```
python tools/store_secret.py <NOME> --repo <dono>/<repo> --prefix <prefixo>
```

Sem `--repo` vale a variável `GH_REPO` ou, na falta dela, o repositório da pasta atual, que o `git` informa antes de a área de transferência ser lida.

Saída 0: guardado e área de transferência limpa, ou deixada como está porque há outra cópia nela (a mensagem avisa). 1: recusado, falha do `gh` ou falha na limpeza (a mensagem diz qual). 2: nome ou parâmetro inválido, nome que é o próprio segredo, repositório não encontrado, falta do `gh` ou do PowerShell, ou área de transferência que não pôde ser lida, também quando o texto não cabe em UTF-8. 3: o `gh` passou do limite de tempo e o resultado é desconhecido: o segredo pode ter sido guardado; confira a data com `gh secret list` ou rode de novo.

O nome é recusado como o próprio segredo quando é igual ao texto da área de transferência ou começa com o texto de `--prefix`, sem diferenciar maiúsculas. A mensagem não mostra nenhum dos dois, e a área de transferência fica como está.

A limpeza não apaga o histórico da área de transferência do Windows (Win+V) nem cópias sincronizadas; apague por lá se o histórico estiver ligado.

| Chave | Padrão | Opção | Efeito |
|---|---|---|---|
| `secret.gh` | `gh` | | Executável do GitHub CLI: nome ou caminho absoluto. |
| `secret.powershell` | `powershell.exe` | | Executável que lê e limpa a área de transferência: nome ou caminho absoluto. |
| `secret.timeout_seconds` | 60 | | Limite de cada execução. |
| `secret.min_length` | 8 | `--min-length` | Menor segredo aceito. |
| `secret.trim` | `true` | | Tira espaços e quebras de linha das pontas; desligue se o valor precisar dos espaços das pontas. Desligado, um valor que termina em quebra de linha é recusado, porque o `gh secret set` a descartaria. |
| `secret.clear_on_failure` | `false` | | Limpa a área de transferência também quando nada foi guardado ou o resultado é desconhecido. |

`--prefix` é opcional e não tem padrão; `--config` troca o arquivo de parâmetros.

## Conferência dos parâmetros

As três ferramentas conferem o tipo e a faixa de cada chave que usam antes de ler a área de transferência, o script ou o prompt. Valor inválido encerra com saída 2 e uma mensagem que diz a chave e o que ela aceita, como `secret.trim must be true or false`. O texto `"false"` não vale como `false`, e tempos e tamanhos têm de ser maiores que zero. Cada armadilha precisa das quatro chaves, e a mensagem traz o nome do arquivo e a chave. Arquivo de `--config` que falta, não pode ser lido ou não é TOML válido também encerra com saída 2 e uma mensagem com o nome dele.

## Onde os executáveis são procurados

`check_script.py`, `store_secret.py` e a chave `sheet.git_bash` procuram um nome só nas pastas absolutas do PATH e rodam o caminho encontrado. A pasta atual e entradas relativas do PATH ficam de fora, e no Windows também as que partem da raiz da unidade atual, como `\tools`, para um `gh.exe` ou `powershell.exe` deixado ali não rodar nem receber o segredo. Caminho relativo na configuração é recusado como não encontrado.

Os processos que `store_secret.py` abre rodam na pasta do próprio executável, com um PATH só de entradas absolutas e com `NoDefaultCurrentDirectoryInExePath` definida, para um programa chamado por eles também não ser procurado na pasta atual.

## Ainda não coberto

A entrega do texto composto à sessão ([#905](https://github.com/n33miaz/ai-develop-setup/issues/905)): o daemon digita só o título da tarefa, em uma linha, e ainda não lê a ficha nem chama a composição.
