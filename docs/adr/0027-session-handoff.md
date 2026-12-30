# 0027. Session handoff

Status: aceita em 28/11/2026

## Contexto

Sessões longas precisam de continuidade quando a janela de contexto cresce. A troca de perfil da [ADR 0022](0022-account-profile-folders-and-automatic-switching.md) e a oferta de outro modelo após recusa ou interrupção por filtro (#145) também podem iniciar uma sessão nova para o mesmo trabalho.

## Decisão

O produto usa o mesmo mecanismo para os três gatilhos. Um componente prepara o documento de estado e o prompt de abertura a partir do contexto autorizado da sessão de origem. A integração só oferece a passagem depois que o documento passa na conferência a frio. A proposta identifica a sessão de origem. Com o aceite, o produto guarda os dois textos. A nova sessão começa pelo prompt de abertura, que manda ler o documento de estado mantido pelo produto.

O padrão é `propose`, que autoriza a continuidade após o aceite. Cada passagem exige consentimento do usuário, com identificação opaca, canal local ou remoto e referência ao evento de aceite emitido pelo aparelho do usuário. Antes de encaminhar uma troca de conta à política de passagem, a integração aplica o modo de troca da ferramenta definido pela ADR 0022, incluindo a exigência de decisão manual quando aplicável.

Regra única para os dois modos ativos: nenhuma passagem segue sem consentimento confirmado para ela. Em `auto-with-consent`, só as passagens por contexto e por troca de conta podem ser iniciadas automaticamente depois desse consentimento. O gatilho `model_refusal` nunca é automático, em nenhum modo: começa sempre por uma proposta com as alternativas e só segue com um aceite específico, emitido por um aparelho do dono da linhagem, que nomeia a alternativa escolhida. Após recusa ou interrupção por filtro, o destino respeita as políticas aplicáveis a ele.

O aceite antecede o registro: o instante do evento de consentimento (`event.ts`) deve ser anterior ou igual à criação do registro (`record.created_at`). Como o aparelho e o produto usam relógios próprios, o evento pode ser posterior à criação por no máximo `max_consent_clock_drift_secs`, inteiro de 0 a 300 com padrão 5 em [`defaults/handoff.toml`](../../defaults/handoff.toml). Com 0, qualquer evento posterior à criação é recusado. A comparação é entre instantes, com frações de segundo, e um instante ilegível recusa a passagem. A regra vale para todos os gatilhos, inclusive a recusa de modelo.

### Documento de estado

O documento tem sete campos obrigatórios.

- **Objetivo.** Resultado que a sessão deve alcançar e como reconhecer que foi alcançado.
- **Pendências.** Trabalho em aberto e impedimentos conhecidos.
- **Próximo primeiro passo.** Primeira ação concreta, onde executá-la e como conferir o resultado.
- **Decisões.** Cada decisão autônoma ocupa uma linha no formato `decisão - por quê - custo se estiver errada`.
- **Regras em vigor.** Restrições e permissões que a nova sessão precisa respeitar.
- **Localização dos artefatos.** Referência autorizada e finalidade de cada arquivo citado.
- **Recuperação.** Ação a tomar se uma conferência falhar, com indicação de onde retomar com segurança.

Quando não houver pendências, decisões ou arquivos a citar, o campo correspondente declara essa ausência.

### Conferência a frio

A integração deve automatizar esta lista de verificação antes de oferecer a passagem. A leitura começa pelo documento e pode abrir apenas os arquivos que ele cita, dentro do limite configurado. O histórico da sessão, o prompt de abertura e arquivos alcançados por referências indiretas ficam fora da leitura.

- Conferir que os sete campos estão preenchidos, que cada decisão segue o formato previsto e que o documento cabe no teto de tamanho.
- Contar os arquivos distintos citados e conferir que cada referência pode ser resolvida no acervo autorizado do usuário e que o arquivo está legível.
- Identificar o objetivo, as pendências e as regras aplicáveis. Enunciar a primeira ação, onde executá-la e como conferir seu resultado com o material disponível.
- Identificar a ação de recuperação caso a conferência falhe. Reprovar a passagem se alguma dessas respostas depender de informação ausente, ambígua ou fora do material permitido.

Se qualquer item falhar, a integração retém a passagem e informa na sessão de origem qual item falhou, sem reproduzir conteúdo protegido. A sessão de origem corrige o documento ou a referência e a integração repete a lista inteira antes de oferecer a passagem. Se a origem estiver indisponível, a retomada fica manual.

A integração lê dois parâmetros com os seguintes padrões propostos.

- `max_state_document_bytes` limita o documento a 8.192 bytes em UTF-8, incluindo títulos e quebras de linha.
- `max_referenced_files` limita a dois o número de arquivos distintos citados pelo documento. O próprio documento fica fora da contagem.

### Oferta de outro modelo após recusa ou filtro

A detecção é registrada pelo evento `urn:ads:event:session.refusal_detected:1`, só com metadados: sessão, ferramenta, provedor, modelo e tipo (`refusal` ou `safety_filter`). O texto do pedido e o da resposta não entram no evento. O modelo é uma referência curta ao catálogo configurado (minúsculas, dígitos e `. _ -`, até 48 caracteres), nunca texto da sessão; o núcleo só monta o evento para uma combinação de ferramenta, provedor e modelo que existe no catálogo.

O núcleo monta a oferta a partir das recusas do mesmo trabalho, da mais antiga para a mais nova. A sessão de origem é a da última recusa. As alternativas saem do catálogo na ordem do roteador, com as mesmas regras de sensibilidade, faixa e cota. Ficam de fora:

- toda combinação de ferramenta e modelo que já recusou, com qualquer provedor ou esforço;
- rotas bloqueadas por cota;
- rotas repetidas com a mesma ferramenta, provedor e modelo.

Não há oferta quando `enabled = false`, quando a passagem está em `off`, quando o orçamento da tarefa manda parar ou quando nenhuma alternativa sobra. Os parâmetros ficam em [`defaults/refusal.toml`](../../defaults/refusal.toml):

- `scope`: qualquer ferramenta ou só outros modelos da mesma;
- `order`: ordem do roteador, outras ferramentas primeiro (padrão) ou mesma ferramenta primeiro;
- `max_alternatives`: quantidade de alternativas.

A oferta identifica cada alternativa pelo id do candidato no catálogo. A rota exige um evento `accepted` de `session.handoff:4` para a mesma passagem e sessão de origem, com o gatilho `model_refusal`, o canal do aceite e o `alternative_id` da rota escolhida. O núcleo consulta o registro de aparelhos usado no replay da fila para confirmar que o aparelho pertencia ao dono da linhagem no instante do aceite. Só a alternativa aceita pode iniciar a nova sessão, que recebe o contexto pela passagem desta ADR.

### Registro e isolamento

Cada sessão usa o nome `<projeto> n<N> · <data>`, com o apelido do projeto como nome da linhagem, `n1` para a origem e data UTC no formato `AAAA-MM-DD`. Cada passagem cria a sessão seguinte e aponta para a passagem que criou sua origem, quando houver. O registro autorizado vincula as duas sessões e referencia os dois artefatos do produto.

O contrato [`record.session-handoff:2`](../../contracts/schemas/record.session-handoff.v2.schema.json) referencia o documento por `state_document_id` e o prompt por `opening_prompt_id`. O contrato [`event.session.handoff:4`](../../contracts/schemas/event.session.handoff.v4.schema.json) registra a proposta, o aceite ou a recusa em `status`, com o `trigger` e, para aceite ou recusa, o `channel` e o aparelho autor. Os sete campos do documento e o resultado da conferência a frio estão ausentes dos dois contratos.

Credenciais, conteúdo de login de ferramentas, arquivos de perfil protegidos por C1 e segredos do cofre ficam fora do documento, do prompt, dos eventos e do registro. A futura integração deve restringir a entrada ao contexto autorizado e verificar ambos os artefatos antes de guardar ou entregar qualquer texto. Referências só podem ser resolvidas dentro do acervo do usuário que autorizou a passagem. Antes de anexar uma passagem, a integração deve conferir que o usuário é o mesmo da linhagem, que o instante de criação não retrocede e que os identificadores de documento e prompt não se repetem na cadeia.

### Anexação à cadeia

O núcleo anexa à cadeia com `append_handoff`, para contexto ou troca de conta, e com `append_refusal_handoff`, para `model_refusal`; a integração deve usar essas funções. A primeira confere o aceite com `verify_consent`. A segunda chama `Offer::accept`, que também exige a alternativa escolhida na oferta, e devolve a rota aceita. Ambas recebem o registro da passagem, o evento do log autenticado e a política de passagem, e recusam anexar com ela em `off`. Exigem a mesma passagem, sessão de origem, referência ao evento, gatilho e canal, além do consentimento em nome do dono da linhagem, emitido por um aparelho dele no instante do aceite. O `state_document_id` do registro deve ser o do documento que passou na conferência a frio antes da oferta. O número do registro e o último documento da cadeia também têm de ser os da sessão conferida, e a numeração das sessões começa em 1. Depois validam a cadeia inteira com o registro conferido no fim; em qualquer erro, a cadeia fica como estava.

## Condição de reversão

Se a passagem perder estado necessário, quebrar o isolamento ou entregar material protegido, usar `off` e retomar o trabalho na sessão de origem ou em uma sessão aberta manualmente. Conservar a cadeia autorizada para diagnóstico com acesso restrito. Se só a oferta após recusa causar problema, usar `enabled = false` em `defaults/refusal.toml`; os outros gatilhos continuam.

## Próximos passos

O orçamento de contexto por papel (aviso e pedido de troca em tokens absolutos, com repetição do pedido e limite de tamanho da transcrição) já é decidido no núcleo, com parâmetros em `defaults/handoff-budget.toml`; falta entregar os avisos. O daemon já mede o contexto a partir do JSON de status da ferramenta e publica a proposta no stream da sessão, só como biblioteca; falta o canal que leva esse JSON até ele. Integrar consentimento, geração dos textos, armazenamento e abertura da sessão no daemon e na interface. Verificar o isolamento, a filtragem de ambos os artefatos e a recuperação em caso de falha antes de ativar o fluxo.

O núcleo já gera os sete campos, recusa campo obrigatório em branco e faz a conferência a frio estrutural com os limites da configuração, exigida para propor a passagem por contexto, a troca de conta e a oferta após recusa. Falta guardar o artefato referenciado por `state_document_id`, resolver as referências no acervo autorizado e julgar ambiguidade de texto, que a conferência estrutural não alcança.

Para a oferta após recusa, falta detectar a recusa e o filtro na saída da ferramenta e emitir o evento. Falta também mostrar a oferta na interface e ligar o registro de aparelhos real ao aceite.
