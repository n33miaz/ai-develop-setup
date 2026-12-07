# 0035. Tool access for headless agents (CLI first, MCP on demand)

Status: proposta.

## Contexto

Medido numa estação de trabalho do mantenedor entre 2026-11-28 e 2026-12-06 (1.393 sessões do Claude Code, cerca de 34 mil chamadas de ferramenta):

- Os agentes chamaram ferramentas MCP 6 vezes; ferramentas de shell (Bash/PowerShell) foram chamadas cerca de 26,7 mil vezes. O trabalho já flui por CLIs (`gh`, `git`, `docker`) e scripts pequenos.
- O Claude Code adia por padrão as definições de ferramentas MCP (tool search), de modo que seus esquemas não entram no contexto inicial; o Codex expõe ferramentas aninhadas por meio da ferramenta JavaScript `exec` e também adia ferramentas MCP. Um servidor MCP com 27 ferramentas e cerca de 113 KB de definições e instruções não apareceu no contexto inicial do Codex (primeiro turno com 16-19 mil tokens).
- O que ainda custa tokens: conectores de `claude.ai` vinculados à conta injetam instruções de servidor e nomes de ferramentas adiadas em toda sessão sem interface. Uma sessão mínima sem interface mediu 32.676 tokens iniciais com um conector e 30.744 com `ENABLE_CLAUDEAI_MCP_SERVERS=false` (1.932 tokens, cerca de 6%); contas com cinco conectores carregam um adicional estimado de 5-13 mil tokens por sessão.
- Saídas grandes de ferramenta são a alavanca restante: 382 leituras de arquivo acima de 20 mil caracteres, 116 `cat`, 39 `git diff` e 36 buscas web no período; cada uma é relida do cache de prompt em todo turno seguinte.

Referências públicas:

- Anthropic, "Code execution with MCP" (2025-11-04)
- Anthropic, "Introducing advanced tool use" (2025-11-24)
- Cloudflare, "Code Mode" (2025-09-26) e "Code Mode: give agents an entire API in 1,000 tokens" (2026-02-20)
- CodeAct (arXiv 2402.01030)
- "From Tool Orchestration to Code Execution: A Study of MCP Design Choices" (arXiv 2602.15945)
- Documentação do Claude Code: "Manage costs" e "MCP"

## Decisão

1. **CLI primeiro, MCP sob demanda.** Preferir uma CLI existente ou um script do repositório a um servidor MCP quando ambos existirem; usar MCP apenas para capacidades sem CLI.
2. **Conectores de conta desligados em execução sem interface.** Execuções sem interface iniciam com os conectores de nível de conta desativados (`ENABLE_CLAUDEAI_MCP_SERVERS=false` ou `disableClaudeAiConnectors`), como parâmetro com esse padrão. Sessões interativas permanecem inalteradas.
3. **Carregamento adiado ligado.** Manter tool search / carregamento adiado ativo; não definir `ENABLE_TOOL_SEARCH=false`.
4. **Sem sandbox própria de execução de código.** Não construir uma sandbox própria para execução de código: ambas as CLIs já oferecem uso de ferramentas orientado a código, e a sandbox extra amplia a superfície de ataque (arXiv 2602.15945 lista 16 classes de ataque) sem ganho medido aqui.
5. **Higiene de saída nos prompts de agentes.** Adotar regras de saída curta: `git diff --stat` antes de um diff completo, `Read` com `offset`/`limit` para arquivos acima de um parâmetro de tamanho, `--json` com filtro de campos no `gh`, e `head`/`tail` em logs. O detalhamento do orçamento de tokens e os relatórios ficam em [`docs/token-budget.md`](../token-budget.md) e [`tools/token_report.py`](../../tools/token_report.py).

## Medição

Linha de base, medida numa estação de trabalho do mantenedor (2026-11-28 a 2026-12-06): 6 chamadas MCP contra ~26,7 mil chamadas de shell em 1.393 sessões; 32.676 tokens iniciais com um conector contra 30.744 com `ENABLE_CLAUDEAI_MCP_SERVERS=false`; 382 leituras acima de 20 mil caracteres, 116 `cat`, 39 `git diff` e 36 buscas web.

Comandos de medição: sessão mínima sem interface (`claude -p`) comparando tokens iniciais com e sem `ENABLE_CLAUDEAI_MCP_SERVERS=false`, e `python tools/token_report.py` sobre os logs de sessão.

Nova medição prevista: 2026-12-20 (duas semanas após a adoção dos padrões).

## Condição de reversão

Se alguma capacidade sem CLI passar a exigir conectores em execução sem interface, o parâmetro que define `ENABLE_CLAUDEAI_MCP_SERVERS=false` pode ser alterado na configuração sem tocar no código. Se o carregamento adiado causar falha de descoberta em algum fluxo específico, o ajuste é feito por servidor/ferramenta, mantendo `ENABLE_TOOL_SEARCH` ativo por padrão.

## Riscos

- **Quebra de fluxo que dependia de conector.** Alguma automação pode esperar um conector de `claude.ai` ativo em sessão sem interface; mitiga-se tornando o desligamento parametrizável.
- **Subutilização de ferramentas MCP legítimas.** A preferência por CLI não bloqueia MCP quando não há CLI equivalente; a regra pede apenas justificativa para novos servidores.
