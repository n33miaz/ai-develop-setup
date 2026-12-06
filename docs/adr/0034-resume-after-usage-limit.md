# 0034. Resume after the usage limit

Status: proposta. Esclarece a [ADR 0027](0027-session-handoff.md) quanto à troca de conta após o limite de uso.

## Contexto

Uma sessão sem interface que termina porque a conta atingiu o limite de uso para de vez. Alguém precisa notar, escrever um prompt novo à mão e recomeçar. Medido numa estação de trabalho do mantenedor: em uma semana, 86 de 1.050 sessões terminaram com o aviso "You've hit your ... limit"; no mesmo dia, cinco execuções avulsas sem interface morreram assim, cada uma pediu um prompt novo escrito à mão e uma deixou um texto provisório no arquivo de resultado.

Um protótipo local na mesma máquina mostrou o caminho: a abertura fixa o identificador da sessão, pede ao agente que anexe o progresso a um arquivo do trabalho e um vigia continua a sessão em outra conta ou na mesma depois do reinício da janela. Com contexto grande, retomar regrava todo o cache do prompt; recomeçar do prompt original com o arquivo de progresso sai mais barato.

As pastas de perfil da [ADR 0022](0022-account-profile-folders-and-automatic-switching.md) guardam o histórico de sessões de cada conta, e o produto nunca abre, lista, copia nem grava arquivos dentro delas (regra C1). Uma sessão aberta numa conta não é encontrada pela ferramenta em outra pasta de perfil.

## Decisão

O núcleo decide, em funções puras de [`limit_resume`](../../crates/core/src/limit_resume.rs), se a sessão foi cortada pelo limite e como continuar. Não abre processo, não lê arquivo e não espera: devolve o plano para a integração executar. Os parâmetros ficam em [`defaults/limit-resume.toml`](../../defaults/limit-resume.toml).

1. **Detecção.** Conta como corte a saída final que, sem espaços nas pontas, não passa de `max_output_chars` caracteres (padrão 500) e tem uma linha que começa com um aviso configurado (`notices`, com `starts_with` e `contains`). A comparação ignora maiúsculas e trata o apóstrofo tipográfico como o simples. Um relatório longo que cita o aviso não conta, nem uma linha que só o cita no meio. O texto do aviso fica na configuração, não no código, porque cada ferramenta tem o seu e ele muda.
2. **Tentativas.** Cada execução tem no máximo `max_attempts` continuações (padrão 4). Na seguinte, o plano é desistir.
3. **Destino.** Nesta ordem:
   - a primeira outra conta com folga, na ordem configurada;
   - a mesma conta, se o reinício informado mais `reset_margin_secs` (padrão 60) já passou: continua agora;
   - sem folga, a espera até o reinício conhecido mais próximo entre a conta cortada e as outras; em empate, a conta cortada e depois a ordem configurada;
   - sem nenhum reinício conhecido, desistir em vez de esperar sem prazo.

   Com `prefer = "same-account"`, a mesma conta já reiniciada passa na frente da outra conta: evita a troca e mantém a retomada possível. O padrão `other-account` segue a ordem acima.
4. **Troca de conta.** Segue o modo de troca da ferramenta (ADR 0022): `manual` nunca usa outra conta; `propose` devolve uma proposta que só segue com confirmação; `auto` segue direto. O Antigravity continua fixo em `manual`. A integração passa só as contas configuradas da ferramenta, por apelido, com a janela observada (aberta, limitada até um instante ou limitada sem previsão).
5. **Retomar ou recomeçar.** Na mesma conta, retoma a sessão pelo identificador enquanto o último contexto não passar de `restart_above_tokens` (padrão 150000; exatamente esse valor ainda retoma). Acima disso, recomeça do prompt original com o arquivo de progresso. Sem medição do contexto, vale `unknown_context` (padrão `resume`). Em outra conta, sempre recomeça: a sessão não está na pasta de perfil de destino, e copiá-la para lá violaria a C1. Nenhum parâmetro liga cópia entre pastas de perfil.
6. **Sem credencial.** As entradas são o texto final da sessão, apelidos de conta, instantes de reinício, contagem de tentativas e tamanho do contexto. Nenhuma credencial, arquivo de perfil ou e-mail entra na decisão.

Retomar mantém a mesma sessão e não é uma passagem da ADR 0027. Recomeçar abre outra execução da mesma tarefa com o prompt que o usuário já deu e o arquivo de progresso que a própria sessão escreveu no espaço de trabalho; não gera documento de passagem nem entra na cadeia. Por isso a continuação em outra conta fica fora do gatilho `account_switch` da ADR 0027 e da exigência de consentimento por passagem: o produto não gera documento de estado, o progresso vem da própria sessão, e o modo `auto` só liga depois do teste de isolamento da ADR 0022. O consentimento para trocar de conta é o do modo de troca da ADR 0022: em `propose`, cada troca espera confirmação. O arquivo de progresso é dado da tarefa: vai só para a sessão seguinte da mesma tarefa e do mesmo usuário.

## Medição

Linha de base, medida numa estação de trabalho do mantenedor: 86 de 1.050 sessões cortadas pelo limite em uma semana e cinco recomeços manuais num dia. A integração conta, por execução, as continuações e as desistências por motivo (`AttemptsExhausted`, `NoKnownReset`) e quantas sessões cortadas ainda pedem recomeço manual. Medir de novo uma semana depois de o vigia entrar em uso; a meta é zero recomeço manual fora das desistências.

## Condição de reversão

Se a continuação repetir trabalho, gastar além do esperado ou trocar de conta indevidamente, usar `enabled = false`: a sessão cortada fica parada, como antes. Se só a troca causar problema, pôr a ferramenta em `switch = "manual"` em `defaults/harnesses.toml`. Se a detecção errar, ajustar `notices` e `max_output_chars`; se trocar de conta sem necessidade, usar `prefer = "same-account"`; se a retomada ficar cara, baixar `restart_above_tokens`.

## Riscos

- **Falso corte.** Uma saída curta que começa com o aviso sem ter sido cortada gera uma continuação. O teto é `max_attempts`, e a integração deve conferir também o código de saída da ferramenta.
- **Janela observada velha.** Uma conta dada como aberta pode já estar no limite; a tentativa seguinte é cortada de novo e conta para o teto.
- **Suspensão de conta.** A troca automática entre contas de assinatura tem o risco descrito em [risks.md](../risks.md#suspensão-de-conta-por-uso-automatizado-de-cli); o padrão `propose` deixa cada troca com o mantenedor.

## Próximos passos

Na integração: fixar o identificador da sessão e pedir o arquivo de progresso na abertura sem interface, ler o instante de reinício do aviso ou do status observado, executar o plano no vigia, contar as tentativas por execução e registrar cada continuação no log de auditoria. Mostrar a proposta de troca na interface.
