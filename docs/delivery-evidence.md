# Evidência de entrega

Regras para quem coordena e para quem executa trabalho sem supervisão. Cada uma diz que evidência a satisfaz, para valer de forma mecânica: sem a evidência, o relatório não diz "pronto".

## Por que existem

Medido numa estação de trabalho do mantenedor, em uma noite de trabalho sem supervisão: 85 PRs juntados e 214 lançamentos de executor. Dos relatos de "pronto" amostrados, 90,5% eram verdadeiros e nenhum era falso, mas 18 afirmações de estado precisaram ser corrigidas depois. O padrão era declarar estável cedo demais:

- uma suíte verde numa execução e vermelha na seguinte (898 de 898, depois 890 de 898);
- uma correção relatada como "roda sozinha" que nunca tinha rodado em produção;
- uma previsão de cota sem medição;
- uma checagem semanal que existia só como instrução e nunca foi agendada.

Estes números são dessa estação, nessa noite; não generalize.

## Regras

| # | Regra | Evidência que a satisfaz |
|---|---|---|
| 1 | "Verde" são duas execuções completas seguidas com o mesmo total | O relatório cita as duas linhas de resumo, com data e hora |
| 2 | "Roda sozinho" exige uma execução real sem supervisão | Linha de log ou arquivo de estado com data, gerado fora de teste |
| 3 | Rotina que depende de o assistente lembrar não é rotina | Tarefa agendada com código de saída legível |
| 4 | Previsão (cota, tempo, disco) cita de onde veio | A medição e o horário em que foi feita |
| 5 | Portão é medido antes de ser ligado | Linha de base, comando, limiar de volta a aviso, data da próxima medição |
| 6 | Status que se prova errado é corrigido no mesmo relatório | Correção datada, com o valor antigo visível |
| 7 | Lotes pequenos: uma issue, uma branch, um PR | Ver a regra 7 abaixo |

### 1. Verde

Duas execuções completas consecutivas da suíte inteira, sem mudança de código entre elas, com o mesmo total (por exemplo `898 passed` e `898 passed`). Execução parcial, filtrada ou com resultado diferente da outra não conta; se os totais divergem, o estado é "instável" e a causa é investigada antes de qualquer "pronto". Compilar ou checar tipos não substitui rodar a suíte ([AGENTS.md](../AGENTS.md), "Código e testes").

### 2. Roda sozinho

Um teste prova a lógica, não a execução autônoma. Para dizer "roda sozinho", cite uma execução real sem ninguém disparando: a linha de log com data e hora, ou o arquivo de estado com a data de gravação. Sem isso, diga "testado, ainda sem execução autônoma observada".

### 3. Rotina

Uma verificação periódica que mora numa instrução ou na memória de um assistente não existe. Ela é uma tarefa agendada (agendador do sistema ou do CI) cujo código de saída pode ser lido por outra pessoa ou processo. Criar a tarefa é decisão do mantenedor ([AGENTS.md](../AGENTS.md), R6: nunca criar tarefas recorrentes por conta própria); o executor entrega o script, o comando de agendamento proposto e o código de saída esperado, e relata a rotina como "pendente de agendamento" até ela existir.

### 4. Previsão

Toda previsão de cota, tempo ou disco traz, na mesma frase ou na linha seguinte: o valor medido, o comando ou a fonte, e o horário da medição. Exemplo: "restam cerca de 40 min de cota (medido às 02:10 com `<comando>`: 61% usado)". Sem medição, escreva "sem medição" em vez de um número.

### 5. Portão

Antes de um portão (CI, hook, limite) bloquear alguém, registre:

1. a linha de base (valor atual medido, com data);
2. o comando que mede;
3. o limiar a partir do qual ele volta a ser só aviso;
4. a data da próxima medição.

Os parâmetros ficam em `defaults/` ([AGENTS.md](../AGENTS.md), P8). O exemplo vivo é [ci-timings.md](ci-timings.md).

### 6. Correção de status

Quando um status anterior se mostra errado, o relatório seguinte o corrige de forma visível, em linha própria: `Correção AAAA-MM-DD: antes "<o que foi dito>"; agora "<o que é verdade>", porque <motivo>`. O texto antigo não é apagado nem trocado em silêncio.

### 7. Lotes pequenos

Uma issue, uma branch, um PR. Agrupar só vale para correções pequenas da mesma área que compartilham um resultado observável, com um commit e um teste de regressão por correção. Nunca se agrupa o que toca segurança, permissões, migrações, workflows ou lançamentos: cada um desses vai sozinho.

## Como aplicar

- O coordenador recusa um relatório que afirme "pronto", "verde", "roda sozinho" ou uma previsão sem a evidência da tabela.
- O executor inclui a evidência no relatório final; se não a tem, escreve o que falta, não o resultado esperado.
- Esta página descreve o que se faz; não cria portão novo. Se virar verificação automática, a regra 5 se aplica a ela.
