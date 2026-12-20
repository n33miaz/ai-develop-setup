# Orçamento de tokens

`tools/token_report.py` mede o gasto de tokens a partir dos logs locais de sessão, para decidir com dado (P7). Os parâmetros ficam em [defaults/token-report.toml](../defaults/token-report.toml); a linha de comando troca só os limites e a lista de pastas ignoradas.

```
python tools/token_report.py [--claude-root DIR]... [--codex-root DIR]... [--deny PASTA]... [--json]
```

Sem `--claude-root` e `--codex-root`, usa `CLAUDE_CONFIG_DIR` e `CODEX_HOME`, ou `~/.claude` e `~/.codex`. Aceita várias pastas de perfil.

## O que lê

- Claude Code: `projects/**/*.jsonl`, só os campos de uso, o id da mensagem, o tipo de sessão e o tamanho das saídas de ferramenta. O texto das mensagens é lido apenas para reconhecer o aviso de limite de uso.
- Codex: `sessions/**/*.jsonl`, só os eventos `token_count` (o total acumulado final e o contexto de cada chamada). Execuções sem cabeça com `--ephemeral` não gravam log; para elas só existe a linha "tokens used" da saída, que este relatório não cobre.
- Nunca abre arquivo cujo nome lembre credencial, nem nada fora dessas duas árvores. O texto de conversa não sai no relatório.
- Mensagens são deduplicadas pelo id, então uma sessão copiada para outro perfil, ou alcançada por junção, conta uma vez. Streaming repetido da mesma mensagem fica com o maior uso de cada campo.
- `deny_folders` pula pastas por caminho, por nome de pasta ou pelo nome codificado de projeto do Claude Code (`C--dev-pasta`). Fica vazia no repositório; cada máquina preenche a sua.

## Tipos de sessão

- `subagent`: registros marcados como cadeia lateral.
- `executor`: execução sem cabeça cujo diretório contém um marcador de worktree (`worktree_markers`).
- `headless`: demais execuções sem cabeça (`headless_entrypoints`; no Codex, o originador de `exec`).
- `interactive`: o resto.

## Colunas

- `weighted`: tokens equivalentes a entrada, com os pesos de `[weights]`. Padrão: entrada 1, escrita de cache de 5 min 1,25, de 1 h 2, saída 5. O peso da leitura de cache vem de `[weights.cache_read]` e é aplicado por requisição, conforme o modelo dela: a primeira chave contida no nome do modelo vence, e `default` vale para modelo desconhecido e para o Codex (o log não traz o modelo). Padrões: `fable-5` 0,025; `opus-5-5` e `sonnet-5-5` 0,05; demais (inclui Haiku e modelos antigos) 0,1. Um número em `cache_read` dentro de `[weights]` (formato de arquivos `--config` anteriores) continua aceito e vale para todos os modelos. Fonte: tabela de preços públicos de cache da Anthropic, conferida em 2026-12-07; remedir os pesos quando os preços mudarem.
- `input`, `write_5m`, `write_1h`, `read`, `output`: tokens brutos de cada componente, sem peso, para comparar execuções quando os pesos mudam.
- `median_init`: mediana do contexto da primeira chamada (entrada + leitura + escrita de cache).
- `max_ctx`: maior contexto de uma chamada no tipo.
- `limit_end`: sessões cuja última resposta é o aviso de limite de uso (`limit_patterns`).
- `big_out`: saídas de ferramenta acima de `tool_output_chars` caracteres.

## Alertas

- Chats interativos acima de `chat_context` (padrão 250000).
- Sessões lançadas numa janela esgotada: a primeira resposta já é o aviso de limite.
- Contexto inicial acima de `initial_context`, que costuma indicar índice de memória ou instruções grandes demais.

## Perfil de lançamento por papel

Sessões sem cabeça iniciadas por automação carregam contexto que não usam e pagam ajustes de cache pensados para o trabalho interativo. Cada ajuste abaixo é opcional, tem o padrão do Claude Code e volta a ele ao remover a flag ou a variável.

| Ajuste | Para quem | Padrão | Como desligar |
| --- | --- | --- | --- |
| `--disable-slash-commands` | papéis que nunca usam skills (coordenação, auditoria, execução) | lista de skills e comandos carregada | não passar a flag |
| `CLAUDE_CODE_PROMPT_CACHE_TTL=5m` | papéis curtos e frequentes (rodadas de coordenação, auditorias somente leitura) | cache de 1 h (escrita a 2x a entrada) | remover a variável |
| `CLAUDE_CODE_AUTO_COMPACT_WINDOW=300000` | sessões avulsas longas | sem compactação antecipada | remover a variável |

Escolha de valores:

- `--disable-slash-commands`: a lista de skills e comandos soma cerca de 6,4 mil tokens à primeira chamada de toda sessão (31.547 tokens de contexto inicial numa worktree real, 25.113 com a flag). A ferramenta Skill foi usada uma vez em cerca de 1.300 sessões automatizadas em quatro dias. Papel que usa skills não passa a flag.
- `CLAUDE_CODE_PROMPT_CACHE_TTL=5m`: o cache de 5 min escreve a 1,25x a entrada, o de 1 h a 2x, e as entradas dos dois não são compartilhadas. Repetindo quatro dias de horários reais de requisição, papéis curtos e frequentes gastaram cerca de 20% menos em cache com 5 min, já contando os acertos perdidos. Executores longos ganham pouco, porque costumam esperar mais de cinco minutos entre chamadas: ficam com o padrão.
- `CLAUDE_CODE_AUTO_COMPACT_WINDOW`: use o mesmo valor de `chat_context` (padrão 250000) como referência de alerta, com folga. Num teste, `100000` compactou entre 68 mil e 76 mil tokens, então `300000` compacta perto de 270 mil. Sessões avulsas chegaram a 450 mil-700 mil tokens sem compactar, e as chamadas acima de 250 mil foram boa parte do custo.
- `--exclude-dynamic-system-prompt-sections` não ajudou entre worktrees do mesmo repositório (leitura de cache 15.987 com a flag, 17.032 sem), então não faz parte do perfil.

Medido numa estação de trabalho do mantenedor em 2026-12-06, Claude Code 2.1.337.

Como medir:

- Contexto inicial: rode duas vezes `claude -p "ok"` na mesma pasta, uma com e outra sem `--disable-slash-commands`, e compare a soma de entrada, leitura e escrita de cache da primeira chamada no log da sessão.
- Antes e depois de cada ajuste: `python tools/token_report.py --json`. Compare por tipo de sessão `median_initial_context` (efeito de `--disable-slash-commands`) e `weighted_tokens` (efeito do TTL, já que a escrita de cache de 5 min e a de 1 h têm pesos distintos em `[weights]`). `max_context` e o alerta de chats acima de `chat_context` mostram o efeito da janela de compactação. O relatório ainda não separa a parcela de escrita de cache por tipo de sessão.
- Remedir uma semana depois de ligar cada ajuste e desfazer o que não reduzir o `weighted` do tipo.

## Linha de base

Medido numa estação de trabalho do mantenedor em 2026-12-05, uma semana: 571 M de tokens equivalentes a entrada em 1.050 sessões do Claude Code; leitura de cache 54%, escrita de cache de 1 h 29%, saída 15%; contexto inicial mediano de 46,6 mil; um chat interativo chegou a 965 mil; um índice de memória de 19 KB somou cerca de 9,2 mil tokens a cada sessão aberta numa pasta. Com pesos de leitura por modelo (2026-12-03 a 2026-12-06, 1.396 sessões): 483 M, com escrita de cache de 1 h 41%, leitura 35% e saída 23%; o peso único 0,1 daria 654 M e leitura 52%, por isso as linhas de base acima, medidas com 0,1, não são comparáveis com as novas. Remedir com o mesmo comando em 2026-12-19.
