# ads-core

Política do produto (tarefas, aprovações, escopo, roteamento e orçamento), sem rede, banco nem PTY.

## Orçamento e roteamento

O [orçamento](src/budget.rs) avalia os quatro tetos do pacote contra o livro-caixa reconciliado da tarefa e o tempo decorrido passado pelo chamador. Conta uma tentativa por linha, inclusive falhas, e soma apenas USD faturável. Para a cota, soma a maior variação positiva entre as janelas de cada linha. Janelas sem par antes/depois e quedas de percentual contribuem zero. O padrão de aviso é 80%, configurável em [budget.toml](../../defaults/budget.toml). Atingir qualquer teto retorna as dimensões atingidas e a razão de cancelamento `budget`.

A [guarda de gasto mensal](src/spend.rs) autoriza e reserva o pior caso de uma chamada paga contra o teto do mês e depois liquida pelo custo real ou devolve a reserva. Desligada ou sem teto, recusa. O mês e o gasto já feito vêm do chamador, a partir do livro-caixa, e um mês posterior começa zerado. O custo de cada chamada é calculado pelo adaptador do provedor ([ads-adapter-api](../adapters/api/README.md#guarda-de-gasto)).

O [roteador](src/routing.rs) interpreta [routing.toml](../../defaults/routing.toml). Recebe tipo, tamanho e sensibilidade da tarefa, um catálogo com os modelos e esforços aceitos e as observações de cota do vínculo atual de cada ferramenta e provedor. Usa a primeira regra compatível, a ordem das faixas, o menor `rank` e depois a ordem lexicográfica dos identificadores e campos da rota. Cada candidato deve permitir explicitamente a classe da tarefa. A observação recente mais nova prevalece, com maior percentual em empate. Sem candidato elegível, a proposta fica vazia.

`shadow` é o padrão e a escolha manual configurada continua em vigor. `manual` só registra essa escolha, `propose` acrescenta a proposta e `auto` explícito retorna os dados da decisão calculada. O fallback em `shadow` e `propose` descreve a alternativa simulada. Quem integra o núcleo fornece o instante e os metadados do envelope e é responsável por publicar os eventos e aplicar decisões.

## Passagem entre sessões

`handoff` avalia os gatilhos da [ADR 0027](../../docs/adr/0027-session-handoff.md), calcula o próximo nome com o instante UTC recebido e valida a cadeia completa, da primeira passagem em diante. Valida vínculos consecutivos, continuidade da sessão de origem, linhagem, sequência sem saltos e unicidade dos identificadores de passagem, de sessão, de documento de estado e de prompt de abertura. Exige em toda a cadeia o usuário que consentiu na primeira passagem e recusa instante de criação anterior ao da passagem anterior; a comparação é entre instantes, não entre textos, e instantes iguais passam. `handoff_chain::session_position` devolve, de uma cadeia válida, o número da sessão e o documento da passagem que a abriu (nenhum na primeira), e não devolve posição para sessão fora de uma cadeia já iniciada.

Antes de anexar uma passagem, o núcleo compara o registro `record.session-handoff:2` com o evento `accepted` de `session.handoff:4` lido do log autenticado. A passagem, a sessão de origem, o gatilho e o canal devem coincidir. O instante do evento não pode passar de `record.created_at` por mais que `max_consent_clock_drift_secs` (padrão 5 segundos). O campo `consent.event_id` deve identificar o evento e `consent.user_id` deve identificar o dono da linhagem a quem o aparelho pertencia no instante do aceite. Duas funções anexam à cadeia:

- `append_handoff`, para contexto ou troca de conta, confere o aceite com `verify_consent`, recusa `model_refusal` e, depois do consentimento, consulta a política recebida (`AppendError::Policy` com a passagem em `off`) e exige que `state_document_id` seja o documento conferido (`AppendError::OtherDocument`);
- `append_refusal_handoff`, para `model_refusal`, confere o aceite com `Offer::accept`, que exige o mesmo vínculo com o registro, inclusive o documento conferido para a oferta (`AcceptError::OtherDocument`), e confere a alternativa escolhida entre as oferecidas, e devolve a rota aceita.

A segunda também recusa com a passagem em `off` (`AcceptError::Policy`). O limiar de contexto vale para a proposta: a anexação não pede nova medição. Depois do aceite e da política, as duas validam a cadeia inteira com o registro conferido no fim. Em qualquer erro (`AppendError`), a cadeia fica como estava. Nenhuma delas grava a cadeia nem abre a sessão.

`handoff_document` gera, a partir de um modelo de entrada que o chamador fornece, o documento de passagem com os sete campos da ADR 0027 (objetivo, trabalho aberto, próximo primeiro passo, decisões no formato `decisão - por quê - custo se estiver errada`, regras em vigor, onde estão as coisas e recuperação) e o prompt de abertura da sessão seguinte. O nome segue `<projeto> n<N> · <data>`, com `N` incrementado a cada passagem; da segunda sessão em diante o documento aponta para o anterior, e a primeira não tem anterior. Cada item é uma linha de texto, com limite de tamanho e de quantidade, para não forjar outra seção. A geração é pura: não lê arquivo, pasta de perfil nem credencial. O evento `session.handoff_proposed:2` valida esse vínculo e leva só metadados da proposta (sessão, limiar, percentual de contexto, `N` e documento anterior), nunca conteúdo da conversa. [`handoff_proposal`](src/handoff_proposal.rs) monta os dados desse evento quando a política propõe por limite de contexto; o envelope e a publicação ficam com quem integra o núcleo.

[`handoff_check`](src/handoff_check.rs) faz a conferência a frio do documento de estado renderizado: teto de `max_state_document_bytes` (padrão 8192 bytes em UTF-8), os sete campos, o formato das decisões e do primeiro passo, e no máximo `max_referenced_files` (padrão 2) arquivos distintos em onde estão as coisas. Quem chama responde se cada referência resolve no acervo autorizado e se é legível; o núcleo não abre arquivo. As falhas não levam texto do documento. `handoff_proposal` só propõe a passagem por contexto depois que o documento da sessão passa; a oferta após recusa (`refusal`) e a troca de conta (`handoff_proposal::account_switch`) exigem o mesmo. As três devolvem o documento conferido (`CheckedDocument`), que só a conferência cria e sem o qual nenhuma passagem é anexada. Referências escritas em texto livre fora de onde estão as coisas não são detectadas.

[`handoff_budget`](src/handoff_budget.rs) planeja os avisos do orçamento de contexto por papel de sessão, em tokens absolutos, com os padrões de [`defaults/handoff-budget.toml`](../../defaults/handoff-budget.toml): coordenação avisa em 200 mil e pede a troca em 250 mil ou com 15 MB de transcrição; tarefa avulsa sem interface avisa em 150 mil e pede a troca em 200 mil; sessão curta só recebe o aviso. O aviso sai uma vez; o pedido de troca se repete a cada 25 mil tokens de crescimento. Quem chama guarda o último aviso dado (`Notified`) e o devolve na observação seguinte; esse estado nunca volta atrás, nem se o contexto encolher após uma compactação. Com a passagem em `off`, nada é avisado. O plano também informa quantos tokens faltam para o ponto de troca, para a linha de status. Só decide: não lê a transcrição, não mede nada e não abre sessão; a troca continua exigindo consentimento.

[`session_name`](src/session_name.rs) monta o nome da sessão seguinte a partir de um padrão configurável, com o padrão `<projeto> n<N> · <data>` de [`defaults/session-naming.toml`](../../defaults/session-naming.toml). Sem nome anterior começa em `n1`; com ele, lê o número e soma um. Quem chama informa a data. Projeto, data, nome anterior e padrão inválidos são recusados com erros tipados. `handoff_document::generate_named` usa esse padrão no documento de passagem e no prompt de abertura, com o número da cadeia; `generate` e `handoff_chain::next_session_name` mantêm o nome fixo, igual ao padrão.

As opções em [`defaults/handoff.toml`](../../defaults/handoff.toml) podem ser trocadas ao carregar outra política. Quem chama fornece a medição, quando disponível, e anexa a passagem aceita com `append_handoff` ou, após recusa de modelo, com `append_refusal_handoff`, que conferem o consentimento para a passagem específica e a política. Nos dois modos ativos, o aceite autoriza a continuidade; a recusa de modelo nunca segue sem ele. Para troca de conta, quem chama aplica primeiro a política da ADR 0022. A decisão do núcleo não abre sessões.

[`refusal`](src/refusal.rs) monta a oferta de outro modelo após recusa ou filtro de segurança, a partir dos eventos `session.refusal_detected:1` do mesmo trabalho. Usa a ordem e as regras do roteador e a cota observada, nunca repete ferramenta e modelo que já recusaram e não oferece nada com orçamento parado, passagem em `off` ou [`defaults/refusal.toml`](../../defaults/refusal.toml) desligado. Havendo o que oferecer, a oferta só sai depois que o documento de estado da sessão passa na conferência a frio. A rota só é aceita com um evento `accepted` de `session.handoff:4` para a mesma passagem e sessão, emitido por um aparelho do dono da linhagem no instante do aceite. O evento deve trazer o gatilho `model_refusal`, o canal e o `alternative_id` da rota escolhida entre as oferecidas. `detected` monta o evento de recusa só para ferramenta, provedor e modelo do catálogo. O núcleo não detecta a recusa nem abre a sessão.

[`memory_layers`](src/memory_layers.rs) lê os parâmetros do gravador de sessões opcional e das camadas de memória ([ADR 0036](../../docs/adr/0036-memory-layers.md), [docs/memory-layers.md](../../docs/memory-layers.md)): gravador desligado por padrão, sem injeção na abertura de sessão sem interface, sem perfil sem modelo e sem provedor pago. `isolation_violations` devolve as sessões guardadas cujo diretório está numa pasta de trabalho isolada (relativo conta como dentro); `health` só conta e `exit_code` vale 1 quando um limite de retenção é ultrapassado; `check_backup_location` exige a cópia fora do perfil e do volume do armazenamento. Os parâmetros ficam em [`defaults/memory-layers.toml`](../../defaults/memory-layers.toml). O núcleo não fala com nenhum gravador.

[`limit_resume`](src/limit_resume.rs) decide como continuar uma sessão sem interface cortada pelo limite de uso da conta ([ADR 0034](../../docs/adr/0034-resume-after-usage-limit.md)). `is_cut_by_limit` só aceita saída final curta com uma linha que começa com um aviso configurado. `plan` prefere outra conta com folga, conforme o modo de troca da ferramenta, depois a mesma conta já reiniciada (ordem invertida com `prefer = "same-account"`), depois a espera pelo reinício conhecido mais próximo; desiste depois de `max_attempts` continuações ou sem reinício conhecido. Na mesma conta, retoma a sessão até `restart_above_tokens` de contexto e recomeça acima disso; em outra conta, sempre recomeça. As entradas são apelidos de conta e instantes, nunca credenciais. Os parâmetros ficam em [`defaults/limit-resume.toml`](../../defaults/limit-resume.toml). O núcleo não abre a sessão nem espera.

[`machine_facts`](src/machine_facts.rs) acrescenta a ficha da máquina ao texto que uma sessão aberta recebe: inteira, até um teto, para executor; só uma linha com o caminho para coordenação. Regras e parâmetros em [docs/machine-facts.md](../../docs/machine-facts.md#ficha-no-prompt). O núcleo não lê a ficha nem envia o texto, e o daemon ainda não chama esta função.

## Grafo do espaço de trabalho

[`graph`](src/graph.rs) monta nós e arestas a partir de entradas que quem chama entrega: arquivos (comuns, relatórios e decisões), pastas, páginas de memória e tarefas, cada uma com data, tamanho e referências já extraídas. Não lê o disco nem o conteúdo de nada. As pastas saem dos caminhos dos arquivos ou vêm direto da origem, que assim entrega também as vazias; as arestas `contains` saem dos caminhos; as demais arestas (`link`, `path`, `name`, `mentions`, `github`, `task`) têm o tipo que quem chama informa. Referência por nome de arquivo só resolve quando um único arquivo tem aquele nome; pull request ou issue (`dono/repositório#número`) vira nó apenas junto de uma aresta. Os caminhos são relativos; absoluto, `.`, `..`, dois-pontos, ponto ou espaço no fim de um componente e nome curto do Windows (`NOME~1`) são recusados. Arquivo dentro de uma pasta de `scope.opaque_folders` não aparece nem tem as referências lidas: a pasta vira um nó opaco sem filhos. Cada componente é comparado pela mesma regra das negações do portão (igual em minúsculas ou em maiúsculas), sem normalização Unicode: um acento composto e um decomposto são nomes diferentes, e a pasta escrita na outra forma não é escondida ([Normalização](#normalização)). Tarefa registrada em um arquivo dessas pastas também fica de fora, com as referências dela, e conta em `hidden_entries`; tarefa com caminho inválido é recusada e conta em `invalid_entries`. Os parâmetros e tetos ficam em [`defaults/graph.toml`](../../defaults/graph.toml); a montagem segue a ordem das entradas e conta em `omitted` tudo o que ficou de fora, por teto, escopo, entrada inválida ou referência sem destino.

[`graph::scan`](src/graph/scan.rs) percorre o espaço de trabalho pela porta de leitura `Tree` (implementada por [`ads-adapter-workspace`](../adapters/workspace/src/lib.rs)) e extrai links Markdown, caminhos e nomes citados entre crases e menções a pull requests e issues, fora de blocos de código, inclusive os abertos dentro de listas e citações. Com `scan_with_memory`, os arquivos de texto de uma pasta de memória viram nós `memory`: links Markdown e `[[nome]]` (nome do arquivo ou `name` do cabeçalho, se único) apontam para páginas, caminhos e nomes entre crases continuam apontando para o espaço de trabalho, e as pastas opacas não se aplicam a ela. Com `scan_with_tasks`, cada `record.queue-task.v3` vira um nó `task` datado pela criação, e só as referências do título (caminhos, nomes, pull requests e issues) entram, como arestas. Caminho absoluto (raiz, unidade ou `~`) ou que sai do espaço de trabalho não vira referência; [`graph::links`](src/graph/links.rs) entrega só os alvos `link` e `path` de um texto já lido. O conteúdo lido não é guardado. Pasta opaca nunca é listada nem lida. Arquivo com nome de segredo (`.env*`, chaves, certificados, cofres, nomes com `secret`, `credential`, `password` ou `token`) entra só com os metadados e nunca é aberto; pasta com nome de segredo nem é listada. Valem também as guardas de nomes compartilhadas de [`cli_login`](src/cli_login.rs): pasta com nome de configuração de um CLI de IA, ou dentro de um perfil configurado, não é listada, e pasta que contém um nome de arquivo de login fica de fora inteira, com as subpastas, mesmo que esse nome seja de um link ou de um item ilegível. De links a porta informa só o nome: nunca são seguidos nem lidos. A regra é pelo nome: um segredo guardado num arquivo de nome comum é lido como qualquer texto. Os parâmetros ficam em [`defaults/graph-scan.toml`](../../defaults/graph-scan.toml).

## Conferência de papel

[`role_check::policy`](src/role_check/policy.rs) decide se o papel da sessão permite um comando de shell ou a edição de um arquivo, com os parâmetros de [`defaults/role-check.toml`](../../defaults/role-check.toml). Devolve permitir ou negar com a regra e a orientação, sem o texto do comando. Só decide: quem a chama é o [hook de papel](../adapters/claude/README.md#hook-de-papel) do adaptador. Comando escondido em variável, apelido do Git, chamada direta à API e arquivo alterado por comando de shell não são reconhecidos. O que não está nas listas abaixo não é lido e cai na regra `unparsed_command`:

- **Mensagem de commit:** só duas opções dão a mensagem, e o commit usa uma delas. `-m` (ou `--message`), que pode se repetir, traz texto literal no próprio comando. `-F` (ou `--file`) aparece uma vez só: `-F -` lê um here-document ou here-string literal do mesmo comando; `-F <arquivo>` lê o disco, e então o commit tem de ser a chamada inteira, sem outro comando ao lado. O conteúdo do arquivo não é conferido. `-C`, `--reuse-message`, `-c`, `--reedit-message`, `--fixup`, `--squash`, `-t` e `--template` são recusadas em qualquer forma, também ao lado de `-m`. `--no-edit` não dá mensagem: `git commit --amend --no-edit` é recusado, e `git commit --amend -m <texto>` é a forma de escrevê-lo. O que `printf`, `echo` ou outro comando imprimiria não é calculado: um commit com a mensagem montada assim não é lido. O trailer de coautor é procurado no texto escrito; se aparece em qualquer comando ao lado de um commit não lido, a resposta é `coauthor_trailer`.
- **Palavras no PowerShell:** o texto de um comando não diz qual PowerShell o executa, e cada versão muda algumas palavras que entrega a um programa. Por isso uma palavra só conta como texto literal, num commit ou no texto dado a outro shell, quando não é vazia, não começa com `--%`, não termina em `\` se tem espaço, e não tem `"` nem caractere de controle além de LF, CR e tabulação. Uma palavra que começa com um só `-` também não pode ter `.` nem `:` antes das aspas: `-m'a.b'` é lida, `-ma.b` não. A mensagem com `"` vai num arquivo, com `git commit -F <arquivo>`. Um `'--%'` entre aspas seguido, na mesma linha, de aspas ou de outro caractere que inicia código deixa o comando inteiro sem leitura. O texto de `iex` e `Invoke-Expression`, quando um deles é a primeira palavra do comando, não passa por programa nenhum e é lido como está escrito. As aspas tipográficas abrem, fecham e dobram aspas como as comuns, mas o valor guarda o caractere escrito.
- **Opções de `git commit`:** uma tabela fechada. As opções de `forbidden_commit_flags` são comparadas com o nome completo de cada opção lida, também quando ela vem abreviada ou num grupo de letras. A forma curta e a longa de uma opção são nomes diferentes.
- **`pwsh` e `powershell`:** uma opção é um `-` seguido de letra, com o nome inteiro e sem diferenciar maiúsculas; no PowerShell o começo também pode ser um `/`, que num shell POSIX é recusado. Os dois aceitam `-NoProfile`, `-NonInteractive`, `-NoLogo`, `-ExecutionPolicy <valor>`, `-Command` (ou `-c`) e `-File`; só o `pwsh` aceita `-WorkingDirectory <valor>`. Outro começo (`--`, `/-`, travessão), abreviação e qualquer outra opção são recusados.
- **Chamada do `cmd`:** antes de `/c` ou `/k`, só `/a`, `/d`, `/q`, `/s`, `/u` e `/e:`, `/f:`, `/v:` com `on` ou `off`, cada um sozinho no seu argumento e sem diferenciar maiúsculas. Num shell POSIX cada uma dessas opções, também `/c` e `/k`, precisa da barra dobrada (`//c`), porque o Git Bash transforma em caminho a palavra que começa com uma só; com uma barra a chamada é recusada. Pelo mesmo motivo, no texto dado ao `cmd`, ao `pwsh` ou ao `powershell` nenhuma palavra do shell POSIX pode começar com uma barra só. Qualquer outra palavra ali é recusada; nenhuma é tomada por arquivo.
- **Texto para `cmd`:** o texto de `/c` e `/k` acaba na primeira quebra de linha (LF ou CRLF), e o que vem depois não é lido como comando, porque o `cmd` não o executa; o que o `cmd` recebe pela entrada padrão é lido inteiro. Só letras, números, espaço, tabulação, quebra de linha e `& | - _ . / : + \ * ? ~`. Cada comando começa por `cd`, `chdir`, `cls`, `dir`, `echo`, `md`, `mkdir`, `type`, `ver` ou `vol`, ou por um programa que as regras conhecem, sem `/` no nome: `git`, os shells desta conferência, `env`, os de `wrappers` e os de `merge_commands` e `publish_commands`. Qualquer outro começo é recusado, também o de um programa comum como `npm`: chame-o sem o `cmd`. Entre várias palavras, uma com espaço chega ao `cmd` entre aspas e também não é lida.
- **Atribuição do PowerShell:** `$x = git commit ...` é lida quando o alvo é uma variável sem aspas, o operador não tem aspas e nada chama o comando com `&` ou `.`.

## Organização de pasta

[`organize`](src/organize.rs) planeja a arrumação de uma pasta escolhida e não toca o disco. Recebe a pasta, a listagem dos itens de primeiro nível (sem seguir links) e a política de [`defaults/organize.toml`](../../defaults/organize.toml); devolve um `record.organize-plan:1` com um movimento por arquivo regular: origem, destino `<categoria>/<nome>`, cópia de segurança em `<backup_dir>/<id do plano>/<nome>` e o consentimento daquele item. Tudo é relativo à pasta escolhida.

- A pasta escolhida passa pela mesma normalização textual do portão (`..`, caminho relativo, variável, rede, curinga e a raiz de um disco são recusados). Um nome da listagem que seja vazio, `.`, `..`, tenha separador, dois-pontos ou caractere de controle recusa a listagem inteira.
- Quem chama passa uma `Fence`: o portão de ações destrutivas (com a pasta do usuário e os caminhos do produto) e as pastas de perfil configuradas dos CLIs de IA. A pasta escolhida tem de ser, ou estar dentro de, uma raiz de trabalho ou de `allowed_roots` do portão (sem nenhuma configurada, nada é planejado). Não há plano para pasta que o portão nega, para pasta de cópia de segurança (`backup_dir`) ou de quarentena, ou dentro delas, para raiz de repositório ou o interior de `.git`, para pasta dentro de uma cujo nome começa com `.claude`, `.codex`, `.copilot`, `.gemini` ou `.qwen`, para listagem com `.claude.json`, `auth.json`, `oauth_creds.json` ou `.credentials.json` (a lista está em [`cli_login`](src/cli_login.rs)), nem para pasta que seja, contenha ou esteja dentro de um perfil informado.
- Se a pasta de uma categoria (ou `other_folder`) aparece na listagem como algo que não é pasta (link, arquivo, especial) ou com mais de um nome que difere só em maiúsculas, os arquivos que iriam para ela ficam em `skipped`; se for a `backup_dir`, nenhum arquivo é movido. `verify` aplica a mesma regra ao registro: recusa o movimento cuja pasta de destino ou de cópia de segurança aparece em `skipped` com motivo diferente de `directory`, e o movimento cuja origem também aparece em `skipped`.
- A política recusa (`FolderName`) categoria, `other_folder` ou `backup_dir` chamada `.git` ou começando com `.claude`, `.codex`, `.copilot`, `.gemini` ou `.qwen`, sem diferenciar maiúsculas: o planejador não cria a pasta que ele mesmo recusaria como raiz.
- Link simbólico, pasta, arquivo especial, arquivo oculto (com `skip_hidden`), nome que colide com uma pasta de destino ou com outro nome da listagem (iguais em minúsculas ou em maiúsculas) e nome inseguro no Windows (em qualquer estilo de raiz, para dispositivo, nome curto e ponto ou espaço no fim) ficam em `skipped`, com o motivo, e nunca viram movimento.
- O plano nasce em ensaio (`dry_run = true`) e todo item nasce sem consentimento. `leave_dry_run` encerra o ensaio sem consentir nada; `grant_consent` marca só os itens nomeados e recusa durante o ensaio ou com nome que não é um movimento planejado; `executable` chama `verify`, que passa de novo a pasta pela cerca e refaz categoria, destino e cópia de segurança de cada item pela política; registro que não confere dá erro e nenhum movimento. Aceito, devolve vazio durante o ensaio e, depois dele, só os itens consentidos. O contrato recusa um plano em ensaio com item consentido.
- `verify` aceita até `max_entries` (padrão 10000, de `defaults/organize.toml`) na soma de `moves` e `skipped`: exatamente o limite passa e um item a mais dá `TooManyEntries`. O teto vale antes de qualquer item ser conferido. Recusa o plano (`RootIsRepository`) se `.git` aparecer como origem de um movimento ou como nome em `skipped`, sem diferenciar maiúsculas de minúsculas e mesmo com `skip_hidden = false`. Um nome de arquivo de credencial em `skipped` dá `RootIsCliConfig`; como origem de um movimento, o item não confere com a política e o erro é `Move` com o índice dele.
- A saída não depende da ordem da listagem. Quem executa (um adaptador) tem de abrir cada nome sem seguir link, listar a pasta de novo para detectar `.git` ou arquivos de credencial no disco e conferir no momento do uso, no caminho resolvido, a cerca com as mesmas regras de escopo, cópia de segurança e quarentena; o planejador não substitui essa conferência. Ele também tem de recusar um destino que já exista, criando-o de forma exclusiva: a cópia de segurança protege só a origem. Vale o mesmo para cada cópia de segurança: `verify` não distingue um registro reescrito por inteiro com o `plan_id` de um plano anterior.

### Organização portátil

[`organize::rules`](src/organize/rules.rs) escreve as regras e o layout de pastas (nunca nomes de arquivos nem caminhos) num TOML com `version`, sem `dry_run` nem `max_entries`, e recusa extensão fora de letras, números, `-`, `_` e `+` ou nome de pasta com `@` ou segredo reconhecido. `parse` lê o arquivo de volta como entrada não confiável: até 64 KiB, versão conhecida, sem chave desconhecida, com as mesmas recusas de nomes; `dry_run`, `max_entries` e `backup_dir` ficam os da máquina e o arquivo não desliga `skip_hidden`.

[`organize::portable`](src/organize/portable.rs) leva a aprovação a outra máquina pelo `record.organize-portable:1`: `export` guarda só o nome e a categoria dos movimentos aprovados de um plano que passa por `verify`, sem pasta, caminho, identificador ou consentimento; `matching` compara esse registro com um plano local e separa os nomes que o dono pode consentir (mesmo nome e mesma categoria) dos que não casaram. `portable_match_case` (padrão `true`) decide se as maiúsculas contam. Os nomes de arquivo aprovados vão no registro; trate o arquivo exportado como dado do dono. [`organization_drift`](src/organization_drift.rs) compara as regras exportadas com as locais (`detect`) e monta a política só com as mudanças aceitas (`accept`). Gravar as regras aceitas e um canal de sincronia entre máquinas não existem.

## Fila contínua

A [política da fila](src/queue.rs) restaura a fila parada e calcula transições usando o registro atual e, quando exigido, o aparelho autenticado. O aparelho autenticado leva o dono a que pertence e o canal (`Channel`, do próprio núcleo, convertido no `via` de cada evento). A política confere esse dono contra o da fila. A partida, o teto de custo e a falta de recursos param a fila com os dados de `queue.stopped` do daemon. Na partida, a restauração considera o retrato e o último estado registrado no log, e registra a parada se qualquer um dos dois indicar a fila ligada.

`change_queue_state` devolve o novo estado junto com os dados do evento (`queue.enabled` ou `queue.stopped` com `reason: owner`), montados do aparelho conferido. Uma mudança para o estado atual é recusada com `Unchanged`, então nunca sai parada para uma fila já parada. O produtor monta o envelope com `actor.id` igual ao `device_id` do aparelho devolvido.

Na partida, `restore_running_task` decide o destino da tarefa cujo último estado é `running`. O chamador passa o estado e a contagem reconstituídos pelo replay, para uma queda entre o log e o retrato não escapar da regra, e diz o que o host de terminal informou sobre a sessão da tarefa (`HostProcess`). A restauração e o cálculo de transições aceitam retratos `record.queue-task:1`, `:2` e `:3`. O [daemon](../daemon/README.md) associa a tarefa à sessão, consulta o host, aplica o prazo e fecha a sessão que reaparecer. Os casos:
- `Keep`: o host lista a sessão com o processo rodando (`Kept`), e a tarefa continua em `running`. O núcleo volta a acompanhar a sessão, e a tentativa termina normalmente, mesmo com a fila parada.
- `AwaitHost`: o host ainda não respondeu (`Unconfirmed`) e não passaram `host_confirm_seconds` (60) desde que o núcleo começou a perguntar. A tarefa fica em `running` no log, sem evento novo, e nada a move até o host responder ou o prazo vencer. Esse estado é só do núcleo: a cada partida ele é calculado de novo.
- `Fail`: o host respondeu que a sessão terminou ou não existe (`Lost`), e a tarefa passa para `failed` com a mesma contagem, porque a tentativa interrompida já foi contada. Uma sessão que terminou enquanto o núcleo estava fora também cai aqui: o resultado dela não é julgado.
- `Abandon`: o prazo venceu sem resposta do host. A tarefa passa para `cancelled` com a mesma contagem e o motivo `host_unconfirmed`. O cancelamento é terminal, inclusive após replay e nova ativação da fila. A sessão anterior pode continuar viva; o daemon não inicia outra tarefa até o host confirmar que ela não existe mais.
- `Cancel`: a contagem é inconsistente (zero ou acima do teto). A tarefa passa para `cancelled` com a contagem gravada, e o chamador encerra o processo se o host o manteve ou o listar depois.

O armazenamento devolve o stream como envelopes (`EventLog::read_queue`). `QueueStreamEvent::from_envelope` lê cada um no contrato do seu tipo, entre as versões que o replay aceita, e recusa tipo desconhecido (`UnknownType`) ou envelope fora do contrato (`Invalid`); `as_log` entrega a forma emprestada que o replay lê.

O replay (`replay_task`) recebe o stream inteiro da fila, a partir de `queue.created` com `seq` 1 e sem buraco, e uma consulta ao cadastro de aparelhos no instante de cada evento. Ele devolve o estado, o saldo, a última âncora e a política vigente, ou o motivo da recusa (`ReplayRefusal`). Além da ordem e do saldo, ele confere:
- todo evento é da fila e do stream `queue/<id>`;
- todo ator que é aparelho pertencia ao dono da fila naquele instante;
- a criação, a ativação, a parada pelo dono e a mudança de política vêm de um aparelho do dono e repetem o dono da fila;
- todo pedido manual, de qualquer tarefa da fila, foi criado por um aparelho do dono;
- a tarefa só entra em `running` com a fila ligada naquele ponto do log;
- `review → done` foi aceito por um aparelho do dono.
- os eventos novos de mudança de estado usam `queue.task_state_changed:2`. O construtor e a leitura do evento exigem `via` para aparelhos e recusam o campo para os demais atores. O replay aceita eventos da `:1` conforme as regras dessa versão.

`replay_queue` reconstrói numa só passada pelo stream o registro de todas as tarefas da fila, em `record.queue-task:3` e na ordem de criação, com a âncora e a política vigente. Aplica a cada tarefa as conferências de `replay_task`, que segue uma só e pula as mudanças das outras. Por isso uma mudança de estado de tarefa nunca criada no stream, ou uma conferência que falha em qualquer tarefa, recusa a fila inteira. Uma tarefa criada duas vezes, mesmo com pedidos distintos, é recusada (`TaskCreation`) pelos dois replays, qualquer que seja a tarefa que `replay_task` segue. `created_at` é o `ts` da criação e `updated_at` o do último evento da tarefa, ou o da criação quando o relógio recuou para antes dela: o registro nunca traz `updated_at` anterior a `created_at`. O título e a ferramenta vêm de `queue.task_created:4`. Para uma tarefa criada pelas versões 1 a 3, que não os registravam, o registro traz `null` nos dois, sem inventar valor, e a interface mostra que não foram registrados. Nenhum evento da fila registra branch nem pull request, então o registro reconstruído não os tem.

O agente e o daemon continuam podendo reprovar e cancelar tarefas. O replay confere a coerência dos atores que o log declara, não a autenticidade deles: o log não é assinado por aparelho, e uma linha forjada é recusada pela cadeia HMAC do armazenamento ([ADR 0021](../../docs/adr/0021-storage-atomic-file-and-cipher.md)). O replay recusa erro do produtor e log montado de forma errada nas conferências acima, mas não compara o `ts` de uma criação com o relógio real (ver abaixo).

Na criação da fila, `new_stopped` (ou `new_local_stopped` para o dono autenticado pela composição local) entrega o registro parado e os dados de `queue.created:2`, que exigem a política completa. `new_local_stopped` recebe o dono e a política como dados e não grava nada; quem garante que só o dono cria a fila é o produtor, que no daemon só grava a criação com a prova de sessão local. O produtor anexa esse evento no `seq` 1, com o aparelho autenticado como ator, antes de usar a fila. O replay confere as admissões contra a política gravada vigente em cada ponto do stream.

Para `queue.created:1`, a política é desconhecida até o primeiro `queue.policy_changed:1`. Nesse trecho o replay reconstrói as tarefas e confere os vínculos, atores, origens únicas, carimbos e transições com o teto gravado em cada tarefa, sem revalidar os limites desconhecidos. As admissões desse trecho continuam contando no histórico quando uma política passa a vigorar. O daemon admite tarefas manuais por `queue.add`, que nesse trecho usa a política embutida, mas ainda não grava mudanças de política pela API.

O dono altera a política por um aparelho autenticado. `change_queue_policy` confere o dono e o último `seq` observado e recebe a política vigente que o replay devolveu. Por `local_ui` e `tray` o dono grava qualquer política. Por `remote_device` ele só aperta, e a mudança nunca admite o que a política vigente recusava: `remote_policy_change`, a regra única usada também pelo replay, compara cada campo da política nova com o da vigente e recusa a mudança inteira se um só ficar mais permissivo, mesmo que os outros apertem (`QueueRefusal::RemotePolicyLoosens`, com o campo). Ficam mais permissivos um teto ou uma tolerância maior (`attempt_limit`, `admission_limit`, `window_admissions`, `manual_window_admissions`, `bug_rule_window_admissions`, `clock_rewind_seconds`) e uma janela mais curta (`window_seconds`). Dois campos não têm sentido mais restrito, e o remoto não os altera em nenhum sentido. Em `host_confirm_seconds`, esperar mais mantém a tarefa presa em `running` e esperar menos cancela uma tarefa cuja sessão pode estar viva. Em `clock_skew_seconds`, uma tolerância maior aceita carimbos mais adiantados, e uma menor faz a âncora do dono mover para o instante dela admissões cobertas que antes contavam na janela, de modo que um pedido antes recusado com `WindowFull` passaria. Sem política vigente (trecho de `queue.created:1`) não há o que comparar, e o remoto é recusado (`RemotePolicyUnknown`). A comparação desestrutura a política inteira: um campo novo não compila até ganhar sentido próprio, e enquanto isso nenhuma mudança remota dele passa. Política igual à vigente é aceita. Pelo canal remoto o dono pode parar a fila, mas não ativá-la nem retomá-la (`RemoteEnable`) nem reancorar o relógio (`RemoteReanchor`); essas ações, como aumentar limites, exigem o aparelho local. Uma recusa não devolve dados de evento, então nada é gravado e o estado não muda. O produtor anexa `queue.policy_changed:1` com o aparelho autenticado como ator e condiciona o append ao mesmo `seq`. O evento fica coberto pela cadeia HMAC. A política entra em vigor após o append e vale para admissões posteriores. O replay confere o dono do aparelho no cadastro e aplica a política na ordem do stream. A `queue.policy_changed:1` com `via: remote_device` passa pela mesma regra contra a política vigente naquele ponto, e a `queue.clock_reanchored:1` com `via: remote_device` é recusada; nos dois casos o replay recusa a fila com `ReplayRefusal::RemoteChange`. O histórico gravado por `local_ui` e `tray` reconstrói como antes. Cada tarefa conserva o teto de tentativas gravado na sua criação.

O replay usa o `ts` do envelope de cada criação como relógio daquela admissão. O armazenamento cobre esse campo pela cadeia HMAC. Como o relógio de cada criação é o próprio carimbo, o replay nunca devolve `AheadOfClock`. Ele confere a política, a origem, os limites, a ordem dos carimbos entre si (`BehindLastAdmission`) e a âncora (`ForeignAnchor`, `AnchorAfterCandidate`, `AnchorAheadOfClock`). Uma criação recusada por uma dessas conferências resulta em `Admission`. A reserva de IDs entre filas cabe ao produtor.

O cadastro responde pelo dono do aparelho em cada instante. Um aparelho mantém o dono que tinha quando agiu, e a revogação é uma marca com data: ela recusa os atos posteriores sem apagar os anteriores. O produtor usa o estado e o saldo reconstituídos antes de autorizar novas transições e reserva a origem na mesma operação que anexa a criação.

[defaults/queue.toml](../../defaults/queue.toml) fornece os limites embutidos para filas novas. Chaves opcionais ausentes usam os padrões distribuídos. `task_list_limit` só limita o que `list_tasks` mostra ao dono: nenhum evento o grava, e a política reconstruída do log traz o valor embutido. Nas filas existentes o produtor usa a política reconstruída do log. A admissão (`can_admit_task`) recebe a política, o relógio, o dono da fila, o aparelho que pediu e a âncora de relógio em `AdmissionContext`. Ela devolve o motivo da recusa (`AdmissionRefusal`), para a interface poder explicá-lo. A admissão recusa:
- criação com teto de tentativas acima do configurado;
- pedido manual que não foi criado por um aparelho do dono da fila, com `actor.id` igual ao do aparelho;
- `task_id` já usado em qualquer fila;
- origem repetida na fila;
- a fila que atingiu o total de admissões (`admission_limit`, 1000), que inclui origens encerradas;
- na janela de `window_seconds` (uma hora) que termina no `ts` da criação:
  - mais de `manual_window_admissions` (10) pedidos manuais;
  - mais de `window_admissions` (10) tarefas vindas de issue ou de regra de bug;
  - mais de `bug_rule_window_admissions` (3) da mesma regra de bug.

`admit_manual_task` decide um pedido manual sobre o stream inteiro da fila, parada ou ligada: reconstrói o stream com `replay_queue`, usa a política em vigor (a embutida, se o stream nunca a gravou), reconhece o mesmo pedido já gravado (`Repeated`, ou `OriginConflict` se o título, a ferramenta ou o apelido mudaram) e aplica a admissão acima. Uma origem gravada por `queue.task_created:1` a `:3`, que não registravam título nem ferramenta, nunca é reconhecida como repetição: o pedido recebe `OriginConflict` mesmo com o conteúdo igual, porque não há como provar que é o mesmo, e nada é gravado. Fora isso, a função aplica a admissão acima. Devolve o `seq` seguinte e os dados de `queue.task_created:4`; quem grava usa o mesmo `now` como `ts`.

`queue.task_created:4` é o contrato das novas gravações: exige um ator aparelho para pedidos manuais, usa os tipos comuns de apelido, de origem e de título e registra o título e a ferramenta da tarefa. O núcleo lê essa versão e o daemon a grava em `queue.add` (`crates/daemon/src/queue.rs`). O registro da tarefa não é gravado à parte: `replay_queue` o reconstrói do stream. `can_admit_creation` e o replay leem as quatro versões da criação, inclusive num mesmo histórico, e a origem repetida é recusada entre versões. O Schema da `:1` aceita pedidos manuais de agente ou daemon, mas o núcleo recusa esses pedidos em todas as versões e exige o vínculo do aparelho com o dono. Os pedidos manuais contam à parte, para que as origens automáticas não ocupem o espaço do dono.

O `ts` da criação vem do relógio do núcleo, nunca do pedido, e o produtor informa esse relógio em `now`. A admissão recusa a criação com `ts` mais de `clock_skew_seconds` (5) adiante de `now` (`AheadOfClock`) ou mais de `clock_rewind_seconds` (300) antes de uma admissão anterior da fila (`BehindLastAdmission`). Na admissão ao vivo, `AheadOfClock` compara o `ts` com o `now` informado pelo produtor, então um carimbo adiantado em relação ao relógio do núcleo não esvazia a janela. Um ajuste pequeno do relógio para trás não trava a fila. No replay, o `now` de cada criação é o próprio `ts`: só a ordem relativa dos carimbos e a âncora são conferidas, não o adiantamento em relação ao relógio real. Uma criação gravada com carimbo adiantado passa no replay. Se o adiantamento passar de `clock_rewind_seconds`, as admissões ao vivo seguintes recebem `BehindLastAdmission` até o relógio alcançar o carimbo ou o dono reancorar a fila ([registro de riscos](../../docs/risks.md#carimbo-adiantado-aceito-no-replay-da-fila)). Uma admissão anterior com `ts` depois do da candidata, dentro da tolerância, continua contando na janela.

Se o relógio do núcleo salta para a frente, `ts` e `now` podem avançar juntos e fazer admissões anteriores ficarem fora da janela. Depois da correção, `BehindLastAdmission` indica que a candidata ficou mais de `clock_rewind_seconds` antes de uma admissão anterior. O motivo tem precedência sobre os limites de quantidade e vale também para pedidos manuais. O dono pode reancorar o relógio da fila para retomar a admissão antes de o relógio voltar à faixa de tolerância. `reanchor_admission_clock` recebe o aparelho do dono, que tem de agir por `local_ui` ou `tray` (`RemoteReanchor` para `remote_device`), o relógio do núcleo no momento do ato (com o mesmo contrato do `ts` da criação), o `seq` sobre o qual o dono agiu e o último `seq` do stream lido do armazenamento. Os dois `seq` têm de ser iguais (`StaleSeq`). A função devolve a âncora (`ClockAnchor`). Na admissão, as criações até esse `seq` com `ts` posterior à âncora e ainda adiante do relógio contam como admitidas no instante da âncora. Elas continuam reservando a origem e ocupando a janela que começa ali. As criações que o relógio já alcançou não se movem, então nem uma âncora antiga tira uma criação comum da janela. A admissão recusa a âncora que cobre o `seq` da candidata ou um posterior (`AnchorAfterCandidate`), porque ela moveria admissões feitas depois do ato do dono. Também recusa a âncora com instante mais de `clock_skew_seconds` adiante do relógio (`AnchorAheadOfClock`). O produtor anexa `queue.clock_reanchored:1` com o aparelho autenticado como ator e o instante da âncora em `ts`. A anexação deve ser condicional ao último `seq` conferido para a âncora cobrir exatamente até `seq - 1`. O replay valida o vínculo do aparelho com o dono no instante do ato, aplica a âncora às criações posteriores e devolve a última âncora para uso nas novas admissões.

Os limites da janela se liberam sozinhos com o tempo. Uma fila que atingiu o total só volta a admitir quando o dono aumenta `admission_limit` pelo aparelho local. Criar outra fila também resolve, mas a chave de deduplicação inclui a fila: a fila nova não herda as origens reservadas, e a mesma issue pode ser admitida de novo.

`AuthenticatedDevice` não tem construtor público. Toda função pública deste crate pode ser chamada por qualquer crate que dependa dele, e a matriz de dependências deixa a camada de autenticação fora do núcleo. Por isso nenhum construtor aqui distingue a camada de autenticação de um chamador que copia o id do aparelho de um pedido. O construtor entra junto com essa camada e com o cadastro de aparelhos. Para o dono agindo pela interface local, cuja conexão a composição já autenticou, `change_local_queue_state` aplica a mesma transição de `change_queue_state` recebendo o dono como dado, sempre com o canal `LocalUi`, e não produz `AuthenticatedDevice`; por isso não abre nenhuma outra política reservada ao dono (mudança de política, reancoragem, aceite de tarefa). A política inicial de `new_local_stopped` e a transição de `change_local_queue_state` são só dados: o daemon as grava apenas dentro de uma chamada que traz a prova de sessão da conexão local, e esta camada não as autentica.

## Ambiente do processo filho

O núcleo expõe a política de [`ads-child-env`](../child-env/src/lib.rs) em `ads_core::child_env`.

Política pura do ambiente que um processo de ferramenta recebe: só passam os nomes da lista permitida que o processo pai tem, escritos como a lista os escreve, mais os valores que o produto define (`TERM`, `COLORTERM`). Nome em `allow` ou em `set` que casa com um padrão negado (`NOME`, `PREFIXO*`, `*SUFIXO`, `*TRECHO*`, sem diferença de maiúsculas) recusa a política na carga; o filtro confere de novo e o descarta. A exceção são os nomes inofensivos listados pelo produto para um padrão em `[env.deny_exceptions]` (por exemplo `WT_SESSION` para `*_SESSION*`); a camada do usuário pode negá-los, mas não criar exceções. Nomes repetidos (pela comparação do sistema: no Windows também letras fora do ASCII, `ÄX` e `äx`), nomes com `=`, `*` ou controle e valores de `set` com NUL ou controle também recusam. Os erros dizem a lista e a posição, nunca o texto recusado. Padrões de nome não reconhecem um segredo sob um nome qualquer: a garantia é que nada de nome reconhecidamente sensível passa e que o que passa está todo em `allow`. Os padrões ficam em [`defaults/harnesses.toml`](../../defaults/harnesses.toml) (`[env]`): a camada do usuário substitui `allow` e `set` e só acrescenta a `deny`. A comparação com `allow` ignora maiúsculas no Windows (`NameCase::Insensitive`). O filtro recebe o ambiente como dado; nesse caso só a caixa ASCII é ignorada e, com dois nomes do pai que só diferem na caixa, vale o escrito igual à lista, senão o menor. Para o ambiente real, `process_env` não lista o ambiente: consulta só cada nome permitido pela política validada, pela busca nativa do sistema, e o filho recebe o nome escrito como a lista o escreve. No Windows essa busca iguala também letras fora do ASCII (`allow = ["äx"]` acha o `ÄX` do pai) e, se o pai tiver duas grafias do mesmo nome, devolve a que o sistema achar primeiro. Isso não abre leitura de nome negado: para o Windows tomar dois nomes como um, os dois têm a mesma forma em maiúsculas, e a conferência de negação já testa o nome permitido nas formas em maiúsculas, em minúsculas e de largura cheia; um nome do pai que um padrão negaria tornaria negado o próprio nome permitido, recusado na carga. `tools/test_env_enumeration.py` reprova código de produção do núcleo e do daemon que liste o ambiente (`env::vars`, `vars_os`).

## Abertura de ferramentas

Em `src/tool_launch/`, o núcleo carrega
[`defaults/harnesses.toml`](../../defaults/harnesses.toml) com as substituições do
usuário em `[tools.<id>]`, `[workdirs]`, `[accounts]` e `[env]`. Outras tabelas de ferramenta
são tratadas pelos adaptadores correspondentes.

Cada adaptador declara a ferramenta com `ads_core::tool_harness!`, que tira do
identificador as chaves dos diagnósticos (`tools.<id>`, `tools.<id>.program`,
`tools.<id>.args`, `tools.<id>.mode`). O trait `Harness` fica aberto: selá-lo
poria a lista de ferramentas, com nomes de fornecedores, no núcleo. Uma
implementação de fora só carrega se o identificador tiver tabela em
`defaults/harnesses.toml`, e aí lê a mesma tabela, com a mesma política, que o
adaptador daquela ferramenta. Identificador sem tabela embutida é recusado com
`MissingKey`, mesmo que o arquivo do usuário traga a tabela completa.

O pedido `session.open` fornece a ferramenta, o apelido da pasta e o tamanho.
`open_params` monta o pedido do contrato `pty-host/1`. A função do núcleo aceita
qualquer `Harness` e recusa em tempo de execução, com `UnknownHarness`, o pedido
de outra ferramenta. Os adaptadores expõem uma versão restrita à configuração da
própria ferramenta: passar a de outra não compila, o que um exemplo de documentação
com `compile_fail` mostra ao lado de um exemplo idêntico que compila (um teste
confere que os dois só diferem na ferramenta).

`Probe` permite conferir a existência do programa e da pasta na hora da
abertura. `DiskProbe` faz essa consulta no disco.

### Perfis de conta

No arquivo de configuração do usuário, `[accounts.<ferramenta>.<apelido>]`
define `profile_dir`. O apelido segue as regras de `workdirs`. O caminho é
absoluto no estilo do sistema em que o núcleo roda e segue as mesmas regras
de sintaxe. A validação compara os componentes do caminho normalizado e
recusa pastas iguais ou aninhadas entre perfis e em relação às pastas de
`[workdirs]`. Configure pastas de perfil sem links simbólicos nem junções
no caminho, conforme o [risco registrado](../../docs/risks.md#contas-por-pasta-de-perfil).
A futura ligação na abertura deve ocorrer após o filtro final de `open_params`.

Em `[tools.<id>]`, `switch` aceita `manual`, `propose` (padrão) e `auto`.
`switch_at_pct` aceita inteiros de 1 a 100, com padrão 90% da cota observada.
Antigravity fica em `manual` sem configuração de troca.

`role` e `can_publish` só são lidos no adaptador com `role_check = true`; em outra ferramenta, ou
com `can_publish` sem `role`, a configuração é recusada na carga. Ler a chave não basta: a sessão não
abre (`LaunchError::RoleHookMissing`) com um papel que o adaptador não consegue impor. O
[Claude](../adapters/claude/README.md#abertura-com-papel) impõe todos, o
[Codex](../adapters/codex/README.md#uso) só `audit`, o
[Copilot](../adapters/copilot/README.md#abertura-de-sessão) só `worker` e `audit` e o
[Antigravity](../adapters/antigravity/README.md#uso) nenhum.

`ProfileBinding` aplica a constante de ambiente do adaptador depois do filtro.
O processo pai e `env.set` continuam sujeitos a `env.deny`. A abertura de
sessões ainda usa o ambiente sem perfil. O teste de isolamento do mantenedor
e a medição de cota precedem a ativação da troca, conforme a
[ADR 0022](../../docs/adr/0022-account-profile-folders-and-automatic-switching.md).

### O que a abertura garante

- Quem pede a sessão escolhe só a ferramenta (pelo nome), o apelido da pasta e o
  tamanho. Programa, argumentos, ambiente e pasta vêm da configuração; o contrato
  do pedido recusa esses campos e a função não tem por onde recebê-los.
- Programa: caminho absoluto e literal, que precisa ser um arquivo existente
  quando a sessão abre. Caminho vazio (o padrão) desliga a ferramenta.
- Modo: só `interactive` (terminal operado pela pessoa); `headless` e chaves
  desconhecidas recusam a configuração.
- Formas de caminho recusadas no programa e na pasta: relativo (inclusive `C:pasta`
  e `\pasta`), variável (`%VAR%`, `$VAR`), `~`, `..`, caminho de rede, prefixos
  `\?\` e `\.\`, fluxo alternativo (`arquivo:fluxo`), nome curto do Windows
  (`NOME~1`), nome de dispositivo (`NUL`, `COM1`), componente terminado em ponto
  ou espaço, caracteres reservados, curinga e caractere de controle. Caminho
  escrito no estilo do outro sistema (`/usr/bin/x` no Windows, `C:\x.exe` fora
  dele) é recusado na carga, com erro próprio; `HostRules` diz à carga as regras
  do sistema (`HostRules::host()` fora dos testes).
- Argumentos: só os fixos da configuração, na ordem dela; com caractere de
  controle, a configuração é recusada.
- Pasta: o apelido precisa estar em `[workdirs]` (comparação exata) e a pasta
  precisa existir. A raiz de uma unidade ou `/` é recusada, para a ferramenta não
  trabalhar no disco inteiro. A pasta vai sempre preenchida, para o processo dos
  terminais nunca cair na pasta atual dele.
- Ambiente: exatamente os nomes de `env.allow` que o processo pai tem, mais os
  valores de `env.set` (`TERM`, `COLORTERM`). Nome em `allow` ou em `set` que
  casa com `env.deny` recusa a configuração, e o filtro ainda o descarta se
  chegar até ele. Os padrões negados cobrem o nome de credenciais (`*TOKEN*`,
  `*SECRET*`, `*PASSWORD*`, `*API_KEY*`, `*_KEY` e outros), o de variáveis que
  apontam para elas (`*_KEY_FILE`, `GOOGLE_APPLICATION_CREDENTIALS`) e a
  configuração de login de ferramentas e provedores (`CLAUDE_*`, `ANTHROPIC_*`,
  `OPENAI_*`, `CODEX_*`, `GH_*`, `AWS_*` e outros; lista completa no arquivo). A
  camada do usuário só acrescenta padrões a `deny`. Valor de `set` com NUL ou
  outro caractere de controle é recusado; valor do pai com NUL é ignorado.
- Erros de configuração e de abertura não carregam caminho, valor, nome de
  variável nem o texto do analisador de TOML: só a chave, a posição na lista, a
  linha ou um código.

### O que a abertura não garante

- Um padrão de nome não reconhece um segredo guardado sob um nome comum
  (`MEU_VALOR=<token>`): o que se garante é que nenhuma variável de nome
  reconhecidamente sensível passa e que tudo o que passa está em `env.allow`,
  revisável num lugar só.
- O que a ferramenta faz depois de aberta: o agente lê e edita arquivos conforme
  as permissões do processo, na pasta escolhida e fora dela; o portão de ações do
  produto não cobre o que se faz dentro do terminal.
- O login da ferramenta: fica com ela, no lugar padrão dela, achado pela pasta do
  usuário. As variáveis da pasta de configuração (`CLAUDE_CONFIG_DIR`,
  `CODEX_HOME`) e as demais que redirecionam o login não passam.
- A abertura resolve links do programa e da pasta de trabalho, aplica as regras
  de caminho ao destino e passa o caminho resolvido ao host. Veja os
  [riscos de troca de caminho](../../docs/risks.md#programa-ou-pasta-configurados-por-um-link).
- Que o programa seja o certo: confere-se que o arquivo existe, não quem o
  assinou. O arquivo pode sumir entre a conferência e a abertura; aí quem falha é
  a abertura no processo dos terminais.
- No Windows, programas `.cmd` e `.bat` (instalações por npm) rodam pelo
  `cmd.exe`, com as regras de aspas dele. Como os argumentos vêm só da
  configuração, isso fica documentado, não tratado.

### Testes

`cargo test -p ads-core -j 2` roda a suíte de abertura
(`src/tool_launch/tests/suite.rs`) com uma ferramenta que só existe nos testes,
com tabela própria acrescentada aos padrões. Cada adaptador roda a mesma suíte
com o seu identificador.

## Portão de ações destrutivas (`src/gate/`)

Nenhuma ação sobre o sistema de arquivos é executada sem passar por aqui. O portão não toca o disco: recebe o plano como dado e responde se, e como o quê, ele pode rodar. Os tipos só se encaixam de um jeito: o pedido só vira plano pela normalização, o veredito só sai de `classify`, a ação só nasce de um veredito (a de um veredito negado já nasce no estado final) e a licença de execução só sai de uma ação cujo hash do plano e cuja aprovação conferem. O que o portão escreve (eventos e o registro do plano) segue os contratos de [`contracts/`](../../contracts/README.md#portão-de-ações), e o estado de uma ação se reconstrói só desses eventos.

| Arquivo | O que faz |
|---|---|
| `path.rs` | Normalização de caminhos absolutos, Windows e POSIX, só por texto (sem `std::path`, para julgar igual em qualquer sistema). |
| `plan.rs` | Plano de ação (operação, alvos na ordem canônica, raiz de trabalho, estimativa) e o `plan_hash`. |
| `policy.rs` | Parâmetros do portão e as pastas protegidas. Os padrões ficam só em [`defaults/action-gate.toml`](../../defaults/action-gate.toml). |
| `classify.rs` | As regras e os seus códigos, o veredito ou erro de orçamento, a reescrita de apagar como mover para a quarentena e o registro do plano julgado. |
| `machine.rs` | Máquina de estados da ação, a licença de execução e a reconstrução do estado a partir dos eventos (`replay`). Cada transição devolve o evento do contrato. |
| `event.rs` | Valores de domínio, vínculo entre stream e entidade e serialização canônica do plano; a leitura e a escrita usam os contratos gerados. |
| `conversion.rs` | Conversões explícitas, campo a campo, entre os contratos de `ads-contracts` e os valores do portão, com as conferências que o Schema não exprime. |

### Normalização

O plano só existe com todos os caminhos absolutos e normalizados (separadores repetidos e `.` retirados, letra da unidade em maiúscula). Um caminho recusado invalida o plano inteiro; nada é consertado. São recusados:

- caminho relativo, inclusive `C:pasta` e `\pasta`;
- qualquer componente `..` (resolver por texto dá o caminho errado quando há um link no meio);
- variável ou til não expandidos: qualquer `$` ou `%`, e caminho ou componente começando com `~`;
- curinga (`*`, `?`) fora do último componente, e em qualquer lugar da raiz de trabalho ou do destino;
- caminho de rede (`\servidor\pasta`, `//servidor/pasta`) e os prefixos `\?\` e `\.\`;
- no Windows, o que é apelido de outro caminho: nome curto (`NOME~1`), componente terminado em ponto ou espaço, `:` depois da unidade, nomes de dispositivo com qualquer extensão (`NUL`, `nul.txt`, `COM0` a `COM9`, `LPT0` a `LPT9` e os mesmos com `¹`, `²` ou `³`) e `< > " |`;
- caractere de controle; `\` dentro de componente POSIX; lista de alvos vazia.
- o que não cabe no registro do plano: caminho normalizado com mais caracteres que `urn:ads:common:abspath:2`, ou alvo cujo texto inteiro (com o curinga) passa do `subject` do registro, onde uma regra o cita (erro `TooLong`), curinga maior que o `pattern` do registro (`PatternTooLong`) e mais alvos, depois de juntar os repetidos, do que o registro guarda (`TooManyTargets`). Os limites vêm das constantes geradas do contrato (`MAX_CHARS`, `MAX_ITEMS` em `ads-contracts`), não de número copiado.

Alvo com curinga é julgado como a pasta sobre a qual o curinga age: `pasta/*` vale como `pasta`.

#### Identidade de um alvo no Windows

No estilo Windows, dois alvos que só diferem na caixa de letras ASCII, no caminho ou no curinga (`C:\w\Build` e `c:\W\build`, `*.LOG` e `*.log`), são o mesmo alvo: é a mesma medida da contenção que permite (`is_within`). Eles viram um só, com `repo_root` verdadeiro se qualquer grafia o tinha, e fica a grafia que vem primeiro na ordem canônica do contrato (bytes, maiúscula antes de minúscula). A grafia gravada e o `plan_hash` não dependem, então, da ordem do pedido. Letra fora do ASCII (`é` e `É`) e qualquer caixa no estilo POSIX continuam alvos diferentes.

A ordem e a serialização do contrato não mudam: o registro guarda uma grafia real do pedido, para exibição, e o hash é tomado sobre ela. Por isso um plano pedido só como `C:\w\Build` e outro só como `C:\w\build` têm hashes diferentes, e a aprovação de um não serve para o outro. Dobrar a caixa no hash mudaria a serialização canônica e pediria nova versão do registro, sem ganho para o julgamento, que já ignora a caixa ASCII nos dois lados.

Limite conhecido: numa pasta em que o Windows foi configurado para diferenciar caixa, as duas grafias podem ser pastas diferentes, e o plano fica só com uma. Quem executa age sobre a grafia gravada: faz menos do que o pedido, nunca mais.

O Schema `urn:ads:common:abspath:2` recusa o mesmo que esta normalização recusa num caminho já normalizado; um corpus comum (`contracts/corpus/abspath.json`) roda pelos dois e um teste de cada lado cobra o mesmo veredito ([contracts/README.md](../../contracts/README.md#caminho-absoluto-o-schema-e-o-núcleo)). Tudo aqui é comparação de texto: duas grafias Unicode do mesmo nome (NFC e NFD, largura total) são nomes diferentes. Para permitir isso é o lado seguro (a outra grafia fica de fora); para negar é um limite: uma pasta protegida escrita na outra forma de normalização não é reconhecida só pelo texto, e quem executa tem de conferir no disco.

### Regras

Um alvo negado nega o plano inteiro. Comparação por componente (`proj2` não está dentro de `proj`), com duas medidas de "mesmo nome":

- **para permitir** ("está dentro da raiz de trabalho ou de uma raiz permitida", para alvo e para destino): no Windows só a caixa das letras ASCII é ignorada; nos demais, nada. Nomes que só uma dobra de caixa Unicode igualaria (`K` e o sinal Kelvin, `ß` e `SS`) são pastas diferentes e ficam de fora;
- **para negar** (pasta protegida, raiz de trabalho, raiz permitida, quarentena): a comparação mais larga, nos dois estilos, igualando o que qualquer mapeamento de caixa Unicode iguala. Larga de propósito: só serve para negar, nunca para permitir.

| Veredito | Quando |
|---|---|
| Negado | alvo que é raiz de unidade ou `/`; a pasta do usuário ou um ancestral dela; a pasta dos perfis ou o perfil de qualquer usuário; pasta do sistema (ou algo dentro dela); a raiz de trabalho ou algo que a contenha; uma raiz permitida ou algo que a contenha, mesmo que outra raiz a contenha; qualquer coisa que não esteja estritamente dentro da raiz de trabalho ou de uma raiz permitida; raiz de repositório (informada no plano); a pasta de quarentena ou algo que a contenha; o estado do próprio produto (ver abaixo), algo dentro dele ou algo que o contenha, com ou sem curinga |
| Negado | qualquer caminho escrito no estilo que não é o da pasta do usuário (`/c/...` contra `C:\...`): pode ser outra grafia de uma pasta protegida, e o texto sozinho não resolve isso |
| Negado | raiz de trabalho que é ela mesma uma pasta protegida (ou fica dentro do estado do produto); destino de "mover" protegido, fora das raízes permitidas ou dentro de um dos alvos; entrada que o "mover" criaria no destino (`destino/nome do alvo`) protegida, em cima de um dos alvos, ou que é a raiz de trabalho, uma raiz permitida ou a pasta de quarentena (ou contém uma delas) |
| Exige aprovação | apagar recursivo, limpar não rastreados, mover para dentro da quarentena ou apagar simples reescrito para a quarentena, acima do limite de itens ou de bytes, ou sem estimativa (limite zero pede aprovação sempre, qualquer que seja a estimativa); qualquer ação (sobrescrita inclusive) em raiz permitida fora da raiz de trabalho; "mover" com destino fora da raiz de trabalho; apagar algo que já está na quarentena |
| Permitido | o restante dentro da raiz de trabalho |

**Estado do próprio produto.** O banco de auditoria e seus arquivos, a pasta do cofre e da trava e a pasta de controle do lançador entram na política por `GatePolicy::with_product_paths`, que quem compõe o portão chama com os caminhos da configuração do produto (o núcleo não lê disco nem ambiente). A lista só cresce. O alvo que é um deles, fica dentro de um ou contém um é negado (`protected.product_data`), sempre, e não pede aprovação: a ação vem de uma sessão de ferramenta, que não é confiável, e apagar ou mover o log de auditoria apagaria o registro do próprio portão; não há caso legítimo de uma sessão mexer nele. Curinga é julgado pela pasta em que atua, como as demais regras, então `dados\*.log` é negado se `dados` guarda o banco. A raiz de trabalho e o destino de "mover" só são negados quando ficam **dentro** do estado do produto: uma pasta que apenas o contém continua sendo raiz de trabalho e destino, e o que cada mover cria (`destino/nome`, também pelo alcance do curinga) passa pela mesma regra. A comparação é a larga das regras de negar; por isso quem compõe passa todas as grafias de cada caminho: a configurada, a resolvida no disco (links, nome curto, caixa) e a de cada link do caminho, que também é estado do produto.

Os três níveis casam um a um com `urn:ads:common:risk:1`: permitido é `low`, exige aprovação é `medium`, negado é `high`.

#### Códigos de regra

Cada regra tem um código estável (`urn:ads:common:action-rule:1`), que vai no evento `action.denied` e no registro do plano. Um código nunca muda de sentido nem é reaproveitado; regra nova ganha código novo. A lista é a mesma do [`contracts/README.md`](../../contracts/README.md#registro-do-plano), e um teste reprova se alguma das duas ficar para trás.

`<proteção>` é o motivo de a pasta ser protegida: `filesystem_root` (raiz de unidade ou `/`), `user_home` (a pasta do usuário), `user_home_ancestor` (um ancestral dela), `user_profile` (a pasta dos perfis ou o perfil de qualquer usuário), `system_dir` (pasta do sistema), `other_path_style` (caminho no estilo que não é o da pasta do usuário) e `product_data` (estado do próprio produto: o banco de auditoria e seus arquivos, a pasta do cofre e da trava, a pasta de controle do lançador).

| Código | Veredito | Dispara quando | Caminho citado |
|---|---|---|---|
| `protected.<proteção>` | negado | o alvo é uma pasta protegida | o alvo |
| `work_root_protected.<proteção>` | negado | a raiz de trabalho é ela mesma uma pasta protegida | a raiz de trabalho |
| `work_root_itself` | negado | o alvo é a raiz de trabalho ou algo que a contém | o alvo |
| `allowed_root_itself` | negado | o alvo é uma raiz permitida ou algo que a contém, ainda que esteja dentro de outra raiz | o alvo |
| `outside_allowed_roots` | negado | o alvo não está estritamente dentro da raiz de trabalho nem de uma raiz permitida | o alvo |
| `repository_root` | negado | o alvo é raiz de repositório ou worktree, conforme os fatos registrados no plano | o alvo |
| `repository_metadata` | negado | o alvo ou o destino tem um componente `.git`, sem distinguir maiúsculas | o caminho |
| `work_root_unknown` | negado | a política está sem raízes vinculadas, tem uma lista vazia ou a raiz de trabalho não consta da lista | a raiz de trabalho |
| `quarantine_of_other_root` | negado | o alvo ou a entrada que seria movida cruza a quarentena de outro apelido, ou o destino fica dentro dela | o caminho |
| `quarantine_itself` | negado | o alvo é a pasta de quarentena ou algo que a contém | o alvo |
| `destination_protected.<proteção>` | negado | o destino de "mover", ou a entrada que ele criaria no destino, é uma pasta protegida | o destino ou a entrada |
| `destination_outside_allowed_roots` | negado | o destino de "mover" está fora da raiz de trabalho e das raízes permitidas | o destino |
| `destination_inside_target` | negado | o destino de "mover" fica dentro de um dos alvos, ou a entrada que ele criaria cai em cima de um deles (o próprio alvo inclusive: mover para onde já está) | o destino ou a entrada |
| `destination_entry_reserved` | negado | a entrada que o "mover" criaria no destino é a raiz de trabalho, uma raiz permitida ou a pasta de quarentena, ou contém uma delas | a entrada |
| `outside_work_root` | exige aprovação | o alvo está fora da raiz de trabalho (numa raiz permitida; fora delas o plano já está negado) | o alvo |
| `destination_outside_work_root` | exige aprovação | o destino de "mover" está fora da raiz de trabalho | o destino |
| `estimate_unknown` | exige aprovação | operação medida (ver abaixo) sem estimativa | a raiz de trabalho |
| `item_limit_exceeded` | exige aprovação | operação medida com mais itens que `approval_item_limit`, ou com esse limite em zero | a raiz de trabalho |
| `byte_limit_exceeded` | exige aprovação | operação medida com mais bytes que `approval_byte_limit`, ou com esse limite em zero | a raiz de trabalho |
| `quarantine_purge` | exige aprovação | apagar algo que já está na quarentena | o alvo |

Operação medida é apagar recursivo, limpar não rastreados e mover para dentro da pasta de quarentena. O mover entra na lista porque é nisso que um apagar vira ao ser reescrito, e o plano reescrito não diz se o apagar era recursivo: ele é tratado como o recursivo. Por isso o apagar simples, quando é reescrito para a quarentena, também é medido (com a quarentena desligada, não é).

O destino de "mover" é a pasta que recebe os alvos. O que o mover cria ou substitui é `destino/nome do alvo`, e essa entrada passa pelas regras de negar junto com a pasta receptora. Alvo com curinga não diz o nome: vale qualquer filho direto do destino que o curinga possa nomear (`*` e `?`, sem diferença de caixa), e esse filho é conferido contra as pastas reservadas e contra a pasta de **todos** os alvos do plano, a do próprio curinga inclusive. Por isso mover `tmp/*` e `out/a/*` para `out` é negado (o primeiro curinga pode criar `out/a`, sobre a qual o segundo age); mover `pasta/*` para a pasta que contém `pasta` é negado (o curinga pode nomear `pasta`); mover `pasta/*` para a raiz de trabalho com a quarentena ligada é negado (o curinga pode nomear a pasta da quarentena); e mover `pasta/*.log` não é. Na dúvida, o curinga pode nomear. Para alvo literal, a entrada é conferida nos dois sentidos: em cima de um alvo, dentro de um, ou contendo um.

**O veredito é fechado depois de julgar a reescrita.** Quando o apagar vira mover para a quarentena, o plano reescrito, com o destino gerado, passa por todas as regras de um "mover" pedido, antes de o veredito sair; o veredito guarda os motivos dos dois (cada um uma vez) e fica com o nível mais restritivo. Se o destino gerado for negado, o plano inteiro é negado e não é reescrito. Daí a propriedade que um teste cobra: reclassificar `veredito.plan()` dá o mesmo nível e não acha nada que o veredito já não traga.

O registro do plano cita toda regra que disparou, com o caminho, uma entrada por alvo. O evento `action.denied` cita só os códigos das regras que negam, cada um uma vez, na ordem em que dispararam; as que só pedem aprovação ficam no registro.

A chave `classification_match_steps` de [`defaults/action-gate.toml`](../../defaults/action-gate.toml)
limita a classificação de movimentos por passos determinísticos. O plano pedido e o movimento
gerado para quarentena usam o mesmo orçamento. A contagem inclui a indexação de nomes, as
comparações de prefixos de caminhos, o tamanho das entradas no destino e os passos do
casamento de curingas. O padrão comporta 10 mil nomes literais de 100 bytes em destinos comuns.
Ao esgotar o orçamento, `classify` devolve `ClassificationBudgetExceeded` antes de emitir um
veredito. A admissão recusa o plano sem gravar a ação ou emitir licença. Divida o lote ao
exceder o limite.

O diário reclassifica o plano gravado sob o teto vigente a cada consulta. Com um teto menor do
que o plano exige, `JournalGate::inspect` reconstrói o estado pelo histórico autenticado e
devolve `ClassificationBudgetExceeded` em `policy_warning`. Negar, expirar e registrar o
resultado de uma ação já iniciada (`Executed` ou `Fail`) continuam aceitos e gravados; a resposta
traz o mesmo aviso em `policy_warning`. Pedir aprovação, conceder a aprovação e iniciar
(`authorize`) devolvem o erro sem gravar nada e sem emitir licença. Para uma ação que ainda
aguarda aprovação ou início, suba o teto ou negue a ação e divida o plano.

Quarentena por padrão: apagar e apagar recursivo saem do veredito reescritos como "mover para `<raiz de trabalho>/<quarantine_dir>/<16 primeiros hexadecimais do hash do plano pedido>`". É o plano reescrito que recebe o `plan_hash`, a aprovação e a execução.

A política recusa na carga só o que dá para dizer sem a raiz de trabalho, no estilo da própria política (o da pasta do usuário):

- a forma do `quarantine_dir`: relativo, sem `..`, sem componente vazio ou `.` (com a quarentena ligada ou desligada);
- em política Windows, nome que lá não é pasta (`nul`, `com1`), ligada ou desligada;
- em política POSIX, com a quarentena ligada, o subcaminho que alguma raiz de trabalho diferente de `/` poria dentro de uma pasta listada: a pasta de sistema ou de perfis termina onde o subcaminho começa e tem algo antes (`posix_system_dirs = ['/srv/vault']` com `quarantine_dir = 'vault/q'`, para a raiz `/srv`).

Nome só compartilhado com pasta protegida do outro estilo ou do primeiro nível (`etc/q`, `home/q`, `Windows/q` numa raiz qualquer) é pasta comum e carrega. Se o destino gerado é protegido, quem diz é o julgamento da reescrita, com o estilo e a raiz de trabalho de cada plano.

### `plan_hash`

SHA-256 da [serialização canônica dos contratos](../../contracts/README.md#serialização-canônica-do-plan_hash), que este documento não repete: uma linha por campo, em ordem fixa, cada caminho precedido do seu tamanho em bytes, alvos na ordem canônica e sem repetição. A ordem dos alvos no pedido não muda o hash: permutar as mesmas entradas dá o mesmo hash, inclusive quando um alvo se repete no Windows com outra caixa. O hash é tomado sobre a grafia retida, a primeira das repetidas na ordem canônica ([identidade](#identidade-de-um-alvo-no-windows)); por isso `Build` com `build` fica `Build`, mas `build` com `build` fica `build` e dá outro hash. Trocar um alvo, a operação, a raiz, o destino, a estimativa ou a marca de raiz de repositório muda. O vetor de exemplo do contrato (o primeiro dourado válido de `record.action-plan`) é montado por um teste a partir de um plano e tem de dar o mesmo registro e o mesmo hash.

### Registro do plano

Todo veredito vira um `urn:ads:record:action-plan:2` (`Verdict::record`, devolvido por `Action::plan`; a `:1` é só lida, por `ActionPlanRecordV1`): a operação pedida, os alvos na ordem canônica, a raiz de trabalho, a estimativa, o veredito com os códigos, `quarantined` e `destination` (a pasta de quarentena quando o apagar foi reescrito; o destino pedido em "mover"). O registro só existe se cumprir o contrato inteiro, inclusive a ordem dos alvos e o `plan_hash` recalculado dos seus próprios campos; isso vale tanto para o que o núcleo monta quanto para o que ele lê. Caminho, curinga e quantidade de alvos acima dos limites do contrato já são recusados na normalização ([Normalização](#normalização)). O resto é conferido na montagem do registro e, se passa do limite, o plano fica sem registro e, por isso, não vira ação nem evento: a estimativa de itens ou de bytes acima de 2^53 − 1, que vem no pedido, e o que só aparece depois do julgamento, ou seja, mais regras disparadas do que `verdict.reasons` guarda e caminho gerado pelo julgamento (a pasta de quarentena, a entrada que o "mover" criaria citada como motivo) maior que o limite.

### Máquina de estados

```
veredito negado ─> negada

planejada ──(permitido)──────────────────────────────┐
    │                                                ├─ licença ─> executando ─> executada | falhou
    └─(exige aprovação)─> aprovação pedida ─> concedida ┘
                                │
                                └─> aprovação negada | expirada
```

| Transição | Evento | Stream |
|---|---|---|
| veredito negado | `action.denied:1` (o único evento da ação) | `action/<action_id>` |
| veredito permitido ou que exige aprovação | `action.planned:1` | `action/<action_id>` |
| pedir aprovação | `approval.requested:2`, com o `action_id` | `approval/<approval_id>` |
| conceder, negar, expirar | `approval.granted:2`, `approval.denied:2`, `approval.expired:2`, com o `action_id` | `approval/<approval_id>` |
| entregar a licença | `action.started:1`, com a aprovação usada ou `null` | `action/<action_id>` |
| concluir, falhar | `action.executed:1`, `action.failed:1` | `action/<action_id>` |

Toda transição produz exatamente um evento; `id`, instante, `seq`, autor, causa e classe do dado vêm de quem chama, porque o núcleo não tem relógio nem contador. O instante tem de existir no calendário (31 de fevereiro, 29 de fevereiro em ano não bissexto e segundo 60 fora de 23:59 são recusados, como no contrato). O `stream` de todo evento é o da entidade que o próprio `data` nomeia, na escrita e na leitura. A ação de um veredito negado nasce no estado final "negada": não aceita comando nem entrega licença.

Toda transição consome a ação (ela é passada por valor) e nem a ação nem a licença podem ser copiadas: dentro de um processo, uma aprovação rende uma licença e uma licença fecha uma execução, e o compilador recusa o contrário. Comando recusado devolve a ação como estava. As decisões de uma aprovação (conceder, negar, expirar) citam o `action_id` para o qual foram tomadas, no comando e no evento gravado: duas ações com o mesmo plano não dividem uma aprovação, nem em memória nem no log. O núcleo não guarda estado entre chamadas; **entre processos ou depois de uma queda, a unicidade é dever de quem persiste os eventos**: gravar `action.started` de forma atômica, recusando um segundo para a mesma ação, antes de entregar a licença ao executor, e dar cada `approval_id` a uma ação só. O `replay` recusa o log que tenha qualquer um dos dois repetido.

Cada evento é comparado com o anterior da mesma ação, desde o planejamento até o encerramento. Com o padrão zero, a ordem no caminho com aprovação é pedido ≤ concessão ≤ início ≤ fim. Instantes iguais valem (por exemplo, `05Z` e `05.000Z`). A chave `gate_clock_rewind_seconds` em [action-gate.toml](../../defaults/action-gate.toml) aceita de 0 a 60 segundos e mede os recuos com precisão de microssegundos. A chave da fila, `clock_rewind_seconds`, é recusada na configuração do portão. A tolerância é por transição e os recuos podem se acumular. Com 5 segundos, a concessão pode ficar 5 segundos antes do pedido e o início até 10 segundos antes do pedido. A validade da aprovação continua independente da tolerância.

O chamador que executa a operação deve carimbar o resultado com o maior instante entre o relógio e o início registrado. O daemon aplica esse piso tanto ao sucesso quanto à falha, preservando o resultado da operação se o relógio recuar durante a execução.

Um recuo acima do limite devolve `OutOfOrder` ao tentar anexar um evento, preserva o estado e permite repetir a transição com um carimbo dentro do limite. O diário reconstrói as transições na ordem autenticada da gravação. Se um recuo gravado ultrapassar a tolerância vigente, a consulta e o retorno de comandos bem-sucedidos sinalizam `HistoryOutOfOrder` em `policy_warning` quando não houver outro aviso de política. Ao tentar conceder uma aprovação ou iniciar a ação nessas condições, o diário grava `approval.denied` ou `action.failed`, respectivamente, com o código `E_CLOCK_POLICY_CHANGED` e devolve `HistoryOutOfOrder`. Isso permite ler diários antigos sem alteração no formato dos eventos. Fora do diário, `replay_with_clock_rewind` confere todos os carimbos com a tolerância informada.

São recusados, entre outros: licença sem a aprovação que o veredito exigia; plano, aprovação ou licença de outro hash; aprovação de outro `approval_id` ou tomada para outra ação; conceder ou negar com instante anterior ao do pedido; iniciar com instante anterior ao da concessão; conceder ou executar depois da validade; expirar antes dela; segunda licença para a mesma ação; qualquer comando em estado final.

`JournalGate` usa a porta `GateJournal` para gravar o plano e as transições e só devolve a licença depois de o diário confirmar `action.started`. Ao carregar a ação, confere identificadores de evento, sequências por stream e a correspondência do evento inicial com o plano autenticado. O estado é reconstruído com o veredito gravado. A política vigente julga planos novos e é conferida antes de pedir ou conceder aprovação e antes de iniciar uma ação. Se o veredito mudou, o portão devolve `PolicyChanged` depois de gravar `approval.denied` na concessão ou `action.failed` no início, com `E_POLICY_CHANGED`. É preciso planejar uma nova ação para usar a política vigente. A consulta expõe a divergência ou o esgotamento do orçamento de classificação em `policy_warning`. Após reduzir a tolerância, ainda é possível negar ou expirar uma aprovação pendente e registrar o sucesso ou a falha de uma ação iniciada. O novo evento segue a tolerância vigente e as regras de validade da aprovação. Um início já gravado restaura o estado `Executing` sem emitir outra licença. Cada transição passa por `GateJournal::transition`, que carrega o histórico, deixa o portão decidir o próximo evento e o grava; o padrão do traço é `load` seguido de `append`, e uma implementação pode fazer os três sob um só lock (o `EventLog` faz). A porta exige que a implementação autentique o histórico e compare sua extensão na mesma transação que grava a próxima transição. `StartedExecution` prova só a ordem (a licença nasce depois de o diário aceitar a gravação de `action.started`); a durabilidade é a da implementação de `GateJournal`, que é um traço público. No workspace, só o `EventLog` ancorado do armazenamento a garante.

O daemon registra os caminhos de repositório observados como alvos com `repo_root = true`. Ao conferir o veredito vigente, o diário usa esses mesmos alvos. A composição de arquivos existe como biblioteca Rust. Expor ações destrutivas pela API depende de resolver os pré-requisitos abertos ou registrar outra decisão.

### Pré-requisitos de execução da composição local

| Pré-requisito | Garantia e limite |
| --- | --- |
| Cópia de segurança | A quarentena preserva os itens movidos e grava o manifesto antes do primeiro movimento. Uma cópia independente e restaurável, inclusive antes de uma exclusão definitiva, ainda precisa de uma integração que a produza e verifique. O manifesto descreve os itens da leva. |
| Ensaio | `SessionGate::plan` ensaia planos que exigem aprovação e grava os efeitos ou a recusa. `SessionGate::execute` só emite `FileExecutionLicense` para uma ação aprovada se a resposta gravada identificar os efeitos do ensaio da mesma ação e do mesmo plano. Uma concessão antiga sem esse vínculo pode ser consultada e tem a execução recusada. Ações que a política permite sem aprovação continuam usando as verificações do executor. |
| Consentimento | `ApprovalDesk::answer` exige `LocalSession` e grava a resposta antes da concessão. Para executar, a composição exige que a concessão tenha sido causada por uma resposta local afirmativa gravada no diário. A autenticação prova acesso à sessão local, sem atestar a presença física de uma pessoa. |
| Nova conferência | `SessionGate::approved_effects` repete o ensaio antes de gravar o início. A licença leva os efeitos conferidos a `Executor::execute_approved`, que volta a compará-los antes da primeira alteração. `Disk` reabre e verifica as entradas e suas identidades antes de cada alteração. São verificações em disco, com as garantias de identidade do sistema de arquivos descritas no [executor](../adapters/fs/README.md). |
| Estimativa | `ActionPlan` mantém a estimativa declarada como opcional. `check_facts` mede as entradas, reaplica a política e recusa ultrapassar a estimativa presente em um plano aprovado. A licença de ação aprovada leva o inventário de efeitos observado, inclusive quando a estimativa está ausente. |
| Raiz de trabalho | `SessionGate::new` exige raiz configurada. `SessionGate::plan` usa a raiz da sessão e `JournalGate::for_work_root` confere a raiz registrada ao recarregar a ação. O executor confere a contenção em disco a partir de sua cerca. |
| Autor e canal | `ApprovalDesk` atribui o dispositivo configurado e o canal local ao gravar a resposta. A emissão da licença confere o contrato da resposta e a correspondência do ator e do canal com a concessão. Essa prova depende da autenticação local e da integridade do diário ancorado. Os campos de ator e canal do núcleo são metadados e não autenticam o dispositivo por si. |
| Assinatura remota | A composição de arquivos não recebe comandos remotos. A prova depende de integrar um transporte que autentique e verifique a assinatura do comando antes de entregá-lo ao portão. |

`StartedExecution` continua representando o aceite do início pelo diário. As interfaces de nível mais baixo em `ads-core` e `ads-adapter-fs` recebem a autorização do portão e confiam no chamador para fornecer as provas de integração acima. Na composição do daemon, apenas `FileExecutionLicense` encaminha a ação ao executor. O relógio que fornece os instantes continua sendo responsabilidade da composição.

### Estado a partir dos eventos

`replay` recebe os eventos de uma ação, na ordem em que foram gravados (os `action.*` do stream da ação e os `approval.*` da aprovação que o `approval.requested` amarra a ela), e devolve o estado: o mesmo que a máquina tem em memória, em todo passo de todo caminho. A máquina e o `replay` usam a mesma função `estado + evento -> estado`; não há segunda cópia das transições.

O `replay` recusa o que a máquina não escreveria: log vazio; primeiro evento que não seja `action.planned` nem `action.denied`; salto ou evento repetido; qualquer evento depois de um estado final; evento de outra ação, de outro `plan_hash` ou de outra aprovação, inclusive a decisão de aprovação tomada para outra ação de mesmo plano e mesmo `approval_id`; `action.started` sem a aprovação que o plano exige; evento fora da validade da aprovação; decisão com instante anterior ao do pedido e início com instante anterior ao da concessão; `action.planned` de risco `high` ou com elevação; e a versão `:1` dos quatro eventos de aprovação, que não diz de qual ação é. O resultado é só leitura: mostra o estado e não entrega licença.

## Compactação de saída de comandos

[`output_compaction`](src/output_compaction.rs) só decide: `decide`, se a saída de um comando pode ser compactada; `decide_setting`, se a opção pode ser ligada num arquivo de configurações de agente e para quais comandos; `decide_scan`, se o registro da varredura de segurança libera o binário do compactador (commit completo, mesmo SHA-256, cada item apontado aceito com motivo e sem leitura de históricos de sessão). O registro é uma declaração de quem varreu: só o hash é conferido. Quem grava e desfaz é o [`ads-adapter-fs`](../adapters/fs/README.md#compactação-de-saída). Nada instala nem executa um compactador. Os parâmetros estão em [`defaults/output-compaction.toml`](../../defaults/output-compaction.toml):

| Chave | Padrão | Efeito |
|---|---|---|
| `enabled_roles` | `[]` | Papéis que optaram (`executor`, `reviewer`, `router`, `advisor`, `orchestrator`). Vazia: desligado para todos. |
| `commands` | `["git status", "git log", "ls"]` | Comandos compactáveis; só esses três valores são aceitos. |
| `include_diffs` | `false` | Com `false`, recusa `git diff`, `git log` com opções que mostram trechos e `git status -v`. Com `true`, libera os três casos. |
| `case_sensitive_paths` | `false` | Diferencia maiúsculas na comparação de caminhos. |
| `proxy_telemetry` | `false` (também quando a chave falta) | Com `false`, a opção só é ligada junto com as variáveis que desligam a telemetria do compactador. |

As pastas restritas não têm chave própria: quem chama passa as `restricted_paths` da configuração de instruções. A recusa vale quando a pasta atual, uma pasta de trabalho do perfil, um `-C` ou um argumento fica dentro de uma pasta restrita ou a contém, e quando o caminho não pode ser resolvido. Um caminho que começa com `/` e não informa a unidade é comparado com as pastas restritas de qualquer unidade. Um caminho de dispositivo do Windows (`//./` ou `//?/`) conta como não resolvido. Com alguma pasta restrita, `decide` também recusa `ls -RL` e `git status -uall`, que listam o que está atrás dos links encontrados. Nenhuma chave desliga essa exclusão.

`decide_setting` recusa papel desligado, lista de comandos vazia, pastas de trabalho não informadas e pasta de trabalho ou arquivo de configurações que toque uma pasta restrita.

Em `decide`, só passa um comando simples: aspas, escape, encadeamento, redirecionamento, variável, curinga, opção global do `git` além de `-C` e `--no-pager` e qualquer outro programa são recusados.

Quem chama repete o comando quando o compactador falha, talvez depois de já tê-lo rodado. Por isso `decide` só aceita o que pode rodar duas vezes com o efeito de uma: as opções do `git` ficam em [listas fechadas](src/repeatable_command.rs), pelo nome inteiro. Uma opção que grava (`--output`), que roda outro programa (`--ext-diff`, `--show-signature`, `%G` num formato), abreviada ou desconhecida é recusada com `NotRepeatable`, também depois de `--`. `%+G` e `%-G` contam como `%G`. No `git diff`, também é recusado o operando que lê um fluxo: `-` ou um caminho absoluto, ou começado por `..`, que passe por `dev` ou `proc` (menos `/dev/null`). Nenhuma opção do `ls` grava.

Limites: a comparação é textual e não resolve links, junções, montagens, pipes nomeados nem nomes curtos do Windows; o repositório que envolve a pasta atual só é conhecido se vier em `work_folders`; apelidos de shell e a configuração do `git` não são lidos.

[`output_measurement`](src/output_measurement.rs) mede o efeito: `session_bytes` soma os tamanhos das saídas de uma sessão e `LaunchProfile::with_measurement` registra, no perfil de lançamento de um papel, a mediana de bytes por sessão antes (sem compactação) e depois (com ela). Sem sessões num dos lados não há comparação. Quem chama fornece os tamanhos; nada aqui lê sessões nem grava o perfil. Quem os coleta é o [`ads-output-size`](../adapters/claude/README.md#tamanho-das-saídas).

## Integrações opcionais

[`integrations`](src/integrations.rs) lê o catálogo [`defaults/integrations.toml`](../../defaults/integrations.toml) e decide se uma integração de terceiro pode ser ligada; nada é baixado, instalado nem executado. Além da varredura na versão fixada, ligar exige o registro de que os hooks e binários que o scanner não lê foram conferidos à mão nessa mesma versão (`HandReview`); sem ele, ou com o de outra versão ou integração, a decisão bloqueia. O pedido informa as pastas de trabalho do perfil e as `restricted_paths` da configuração de instruções: se alguma pasta de trabalho fica dentro de uma restrita ou a contém, ou não pode ser resolvida, a decisão bloqueia, e sem pastas de trabalho também. A comparação é a mesma da compactação de saída, só textual, e ignora maiúsculas, salvo com `case_sensitive_paths = true` no catálogo. Cada entrada declara o que sai da máquina (`remote_data`, `"none"` quando nada sai) e como a telemetria é desligada (`telemetry`, que diz quando não há o que desligar ou começa com `Unknown:` quando não foi verificado). Os dois textos são obrigatórios e vêm de fatos conferidos nos projetos de origem, na versão citada.

Sem outros bloqueios, o plano responde `NeedsAcknowledgement` com as declarações e só passa a `Enable` quando o pedido devolve em `acknowledged` exatamente esses textos; se o catálogo mudar, o aceite antigo deixa de valer. A linha de status segue a mesma regra e nenhum documento é devolvido antes do aceite. Quando a ferramenta tem uma variável que desliga a telemetria (`telemetry_off_env`), a decisão `Enable` a devolve em `env`: quem chama a define em cada processo da ferramenta enquanto a integração está ligada, sem gravá-la em arquivo, e desligar não deixa nada para desfazer. O núcleo não define variáveis nem inicia processos.

`pinned_version` é uma versão exata (`1.2.3` ou `1.2.3-beta.1`); faixa, tag ou `latest` é recusada na leitura do catálogo. `Enable` devolve em `version` a versão aprovada, que quem chama guarda junto das declarações aceitas. `approval_is_current` diz se essa aprovação ainda vale: quando o catálogo fixa outra versão, retira a fixação, muda uma declaração ou remove a entrada, ela deixa de valer e a ferramenta só volta a ser usada depois de nova decisão (versão nova exige varredura e conferência manual dela; declaração nova exige novo aceite).

## Uma chave em arquivo de configuração

[`settings_key`](src/settings_key.rs) acrescenta e desfaz uma chave num documento JSON recebido como texto, sem mudar os demais bytes: a primeira fatia de lógica da [ADR 0041](../../docs/adr/0041-status-line-settings-writes.md), que segue proposta. Nada aqui lê nem grava arquivo, e nada o chama ainda. `add_key` nunca troca um valor existente; `remove_key` só retira a chave se o valor ainda é o que foi gravado (comparado como JSON, então reformatar o arquivo não impede desfazer). Documento que não é JSON estrito com objeto na raiz, chave repetida no caminho ou pai que não é objeto são recusados. Um objeto pai criado para uma chave aninhada fica, vazio, depois de desfazer.

[`settings_key_toml`](src/settings_key_toml.rs) faz o mesmo em um documento TOML (a chave `tui.status_line` do Codex), também só com texto. A edição só insere ou retira linhas inteiras e só vale se o resultado, lido de novo, for exatamente a mudança pedida: a chave vai para o topo como chave pontuada ou para baixo do cabeçalho da tabela. Ao desfazer, saem as linhas da chave, com os comentários nelas. Uma tabela em linha (`tui = { ... }`) nunca é editada por dentro: acrescentar ou retirar ali é recusado, salvo quando a chave é a única dela e a linha inteira sai; o valor pedido tem de caber em uma linha.

[`status_line`](src/status_line.rs) monta o comando `<programa> --role <papel>` que os adaptadores gravam: o papel padrão vem de [`defaults/status-line.toml`](../../defaults/status-line.toml), e só passam um nome de programa sem caminho nem caracteres de shell e um papel do orçamento de passagem.

## Renderização das instruções

[`instructions`](src/instructions.rs) junta o texto comum e a sobreposição pessoal opcional num bloco entre `<!-- ads:begin instructions vN -->` e `<!-- ads:end -->`, um por ferramenta (`claude`, `agents`, `gemini`, `qwen`), mais uma variante curta para pedidos. Recebe a configuração por struct própria (`Config`); a ligação com o manifesto fica para depois. Os marcadores `{{nome}}` são substituídos em uma passagem; marcador sem valor ou malformado, caminho restrito vazio e bloco acima de `max_bytes` falham com `Error` tipado. No texto-fonte, o prefixo `@other-provider ` marca a linha que manda usar outro provedor e recebe a ressalva configurada ("fora de pasta restrita"); `@long ` marca a linha que a variante curta omite. As pastas restritas saem numa seção no fim do bloco. A precedência, da mais forte, é conversa, repositório, restrita, pessoal e comum (`Layer`); só comum e pessoal são renderizados aqui, e `winner` escolhe entre candidatos em conflito. Função pura: não lê nem grava arquivo.

## Deriva das instruções

[`drift`](src/drift.rs) compara cada alvo de instalação com o bloco renderizado por `instructions`. O hash cobre o bloco entre `<!-- ads:begin instructions vN -->` e `<!-- ads:end -->`, marcadores incluídos, sem diferenciar fim de linha nem espaço no fim da linha. Cada alvo sai `current` (um único par válido de marcadores e hash igual ao esperado), `missing` (arquivo ausente ou sem marcadores) ou `edited` (hash diferente ou marcadores inválidos). A varredura procura, sem diferenciar maiúsculas, as frases de `stale_phrases` em textos passados por quem chama (passagens, regras de pedido, índices de memória) e devolve só a origem, a linha e a frase, nunca o texto da linha. O resultado é um `Report` serializável e um `Summary` de contagens para a linha do painel; a checagem não cria cartão de decisão, e corrigir é reinstalar. A entrada é sempre texto: a leitura dos arquivos e a gravação do relatório ficam com quem chama.

Os parâmetros estão em [`defaults/instructions-drift.toml`](../../defaults/instructions-drift.toml): `stale_phrases` (lista vazia desliga a varredura) e `interval_hours` (1 a 720, padrão 24). `Config::is_due` diz se a checagem agendada deve rodar. O agendamento em si espera o mecanismo de tarefas do daemon.

## Manifesto das camadas de instruções

[`instructions_manifest`](src/instructions_manifest.rs) confere o que o Schema `urn:ads:manifest:instructions:1` não exprime no manifesto de [`defaults/instructions.toml`](../../defaults/instructions.toml). Os marcadores são exatamente os que [`instructions`](src/instructions.rs) escreve e a conferência de deriva procura; a versão do bloco vem do manifesto. Cada `id` de alvo aparece uma vez só, e o `file_name` é o fixado para a ferramenta na tabela da [ADR 0031](../../docs/adr/0031-managed-instructions-block-exception.md) (`check_manifest`, que `render` chama antes de tudo). O texto comum só usa os marcadores `{{nome}}` declarados e não leva marcador de comentário HTML (`<!--`, `-->`), chave dupla solta nem caractere de controle, invisível, separador de linha Unicode ou de direção do texto, o mesmo critério do `rule_text` do Schema. `render` recebe o `id` do alvo e o procura no manifesto já conferido (`UnknownTarget` quando não há alvo com esse `id`): as escolhas `restricted_notice` e `restricted_paths_in_text` vêm sempre do manifesto, nunca de quem chama. Ele preenche os marcadores com valores de tipo fixo (caminhos absolutos, o texto de autoria do modo do devflow e o aviso da trava do manifesto), troca cada um uma vez só e confere o texto final pelo mesmo critério: um valor não acrescenta linha, marcador de comentário nem marcador novo. O aviso da trava só entra quando a lista de pastas restritas não está vazia, e os caminhos só entram no texto do alvo com `restricted_notice` e `restricted_paths_in_text`; nesse caso, um caminho com crase é recusado. `projects_root` e `quarantine_dir` com crase são recusados (`BacktickInValue`), porque o texto comum os põe entre crases. Também é recusado (`RestrictedPathInValue`, que nomeia o marcador e nunca o caminho) o valor que é um caminho restrito, está dentro dele ou o traz inteiro (`/mnt/work/a` para `/work/a`). A comparação é por componentes, com `/` e `\` como separadores, sem contar separador repetido ou final, e sem diferenciar maiúsculas quando um dos dois é caminho do Windows; uma pasta irmã com o mesmo prefixo (`/work/ab` para `/work/a`) não conta, nem a pasta acima (`/work`), que não escreve o caminho restrito. Um caminho restrito numa unidade do Windows é reconhecido nas três grafias (`C:\work`, `/c/work` e `/mnt/c/work`), nos dois lados e sem diferenciar maiúsculas; outro ponto de montagem não é reconhecido como unidade. A exceção é o alvo que já lista os caminhos: ali o valor sobreposto passa, porque não revela nada que o texto não traga. Um texto acima de `limits.rendered_max_bytes` é recusado inteiro, nunca cortado. O que aplica cada regra do texto comum, e o que depende só do texto, está em [`defaults/instructions/enforcement.toml`](../../defaults/instructions/enforcement.toml): regra nova pede uma entrada no mapa (`tools/test_enforcement_map.py`).
