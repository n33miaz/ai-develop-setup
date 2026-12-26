# 0041. Status line settings writes

Status: proposta. Se aceita, substitui em parte a [ADR 0031](0031-managed-instructions-block-exception.md) (item 5) e a [ADR 0022](0022-account-profile-folders-and-automatic-switching.md). Até lá, nada muda: o produto não abre nem grava configuração de ferramenta.

## Contexto

O `ads-status-line` já escreve a linha de contexto, mas nenhuma ferramenta é configurada para chamá-lo. Para isso é preciso gravar uma chave no arquivo de configuração de cada ferramenta, que fica na pasta dela. A regra C1 do [AGENTS.md](../../AGENTS.md) e a ADR 0031 proíbem ler ou gravar configuração nessa pasta. Esse arquivo pode conter segredos (por exemplo, variáveis de ambiente), então a exceção é mais ampla que a do arquivo de instruções.

## Proposta

1. **Alvos fechados.** Um arquivo por ferramenta, com nome fixo no adaptador e pasta registrada pelo usuário, nunca herdada nem descoberta. Cada caminho e formato só entra depois de registrado, com fonte e versão, em [tools.md](../tools.md).

   | Ferramenta | Chave | Indicador |
   |---|---|---|
   | Claude Code | `statusLine` | comando |
   | Codex CLI | `tui.status_line` | itens nativos (`context-used`, `context-window-size`), sem limite próprio |
   | Qwen Code | `ui.statusLine` | comando |
   | Copilot CLI | `footer.showContextWindow` | item nativo |
   | Antigravity CLI | `statusLine` | comando, com `stack_with_default` |

2. **Só a chave alvo muda.** O resto do arquivo fica byte a byte como estava: a edição não serializa o documento de novo. Arquivo ilegível, chave repetida ou formato inesperado: nada é gravado. No Antigravity, `stack_with_default` faz parte da chave alvo.
3. **Nunca sobrescrever.** Se a chave existe com valor que o produto não gravou, ele recusa (mesma regra de `ExistingStatusLine` em `ads-core`).
4. **Cópia, ensaio e confirmação.** Como nos itens 3, 4 e 6 da ADR 0031: cópia exclusiva ao lado antes de mudar, sem seguir links, ensaio como padrão, confirmação sobre a lista de alvos, nada gravado se o arquivo mudou desde o ensaio, releitura depois.
5. **Desfazer.** O produto registra, no estado local, o alvo e o hash do valor gravado. Desfazer retira a chave só se o valor atual confere; não restaura a cópia inteira, para não perder mudanças posteriores.
6. **Conteúdo.** O que é lido não vai para log, banco, tela, rede nem outro arquivo além da cópia; o ensaio mostra só a chave alvo. A cópia não tem permissão mais aberta que a do original.

## Comando

A mesma linha precisa rodar em `cmd.exe`, PowerShell e `sh`. Caminho entre aspas não é executado pelo PowerShell sem `&`, que os outros não aceitam. A proposta é gravar o nome `ads-status-line`, sem caminho, o que exige o binário no pacote e no `PATH` do usuário. Isso precisa ser conferido em cada ferramenta.

## Alternativas

- **Mostrar o trecho para o usuário colar.** Não precisa de exceção; perde backup, desfazer e atualização. É o plano B.
- **Restaurar a cópia inteira ao desfazer.** Mais simples, mas apaga o que a ferramenta ou o usuário gravaram depois.

## Riscos

- A cópia duplica segredos que já estejam no arquivo.
- A ferramenta pode regravar o arquivo entre o ensaio e a escrita; a conferência reduz a janela, mas não há trava comum.
- Uma versão nova pode mudar a chave; a ferramenta sai da tabela até nova conferência.

## Fatias

1. Binário no pacote e no `PATH`.
2. Edição de uma chave e desfazer, como lógica pura em `ads-core`, com testes.
3. Gravação por adaptador (não em `collectors`, que só lê), uma ferramenta por vez, com pastas temporárias e arquivo sentinela.
4. Conferência em cada ferramenta: início sem erro, valor inválido recusado e o comando configurado imprimindo a linha.

## Condição de reversão

Voltar a não gravar se o produto tocar outro arquivo ou chave, gravar sem cópia ou confirmação, ou se um fornecedor publicar termos contra essa edição.
