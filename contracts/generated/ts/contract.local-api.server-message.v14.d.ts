/* Gerado por tools/gen-ts.mjs a partir de schemas/contract.local-api.server-message.v14.schema.json. Não edite à mão. */

/**
 * Mensagem do núcleo à interface. Mensagens do núcleo à interface pelo WebSocket da API local. A versão 14 acrescenta à :13 a resposta de inbox.get.
 */
export type ContractLocalApiServerMessageV14 =
  | CommandResponseV2
  | CommandHarnessListResponseV2
  | CommandQueueGetResponseV3
  | CommandQueueConfiguredResponseV1
  | CommandUsageGetResponseV1
  | CommandInboxGetResponseV1
  | CommandApprovalListResponseV4
  | CommandOrganizePlanResponseV1
  | CommandOrganizeApplyResponseV1
  | EventEnvelopeV1;
/**
 * Resposta de comando. Resposta JSON-RPC 2.0 a um comando: ou result ou error, nunca os dois. A versão 2 fecha a forma do result: o comando foi aceito, e replayed diz se esta é a repetição de um comando já aceito com a mesma chave de idempotência (nada foi executado de novo). O efeito do comando volta como evento, não no result.
 */
export type CommandResponseV2 = {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result?: {
    accepted: true;
    replayed: boolean;
  };
  error?: {
    code: number;
    message: string;
    data?: {};
  };
} & {
  [k: string]: unknown;
};
/**
 * Identificador ULID. Identificador de evento ou de comando: ULID de 26 caracteres em Crockford base32, ordenável por tempo.
 */
export type CommonUlidV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV1 = string;
/**
 * Identificador opaco. Identificador opaco de entidade (tarefa, sessão, aparelho, alias): 1 a 64 caracteres de letras, dígitos e . _ : -, sem espaço nem arroba.
 */
export type CommonIdV11 = string;
/**
 * Título de uma tarefa da fila. Rótulo curto da tarefa, de 1 a 120 caracteres, no alfabeto fixo do Unicode 16 (README, fila contínua): ao menos uma letra ou um número, sem espaço no início, no fim ou repetido e no máximo três marcas combinantes seguidas.
 */
export type CommonQueueTaskTitleV1 = string;
/**
 * Apelido de pasta de trabalho. Nome cadastrado de uma pasta de trabalho, em vez do caminho: minúsculas, dígitos e . _ -, de 1 a 64 caracteres, sem '..', sem terminar em ponto e sem nome de dispositivo do Windows.
 */
export type CommonWorkdirAliasV1 = string;
/**
 * Estado da tarefa da fila. Estados do ciclo de uma tarefa da fila contínua.
 */
export type CommonQueueTaskStateV1 = "queued" | "running" | "review" | "done" | "failed" | "cancelled";
/**
 * Instante em UTC. Instante em UTC no formato RFC 3339 com sufixo Z, com fração opcional de até 6 dígitos.
 */
export type CommonTimestampV1 = string;
/**
 * Digest SHA-256. Digest SHA-256 no formato sha256: seguido de 64 hexadecimais minúsculos.
 */
export type CommonSha256V1 = string;
/**
 * Nível de risco. Nível de risco de uma ação ou tarefa: low, medium ou high.
 */
export type CommonRiskV1 = "low" | "medium" | "high";
/**
 * Plano de ação. O plano de uma ação destrutiva sobre arquivos, como o portão o julgou: a operação pedida, os alvos, a raiz de trabalho, a estimativa do ensaio, o veredito com as regras que dispararam, se o apagar virou mover para a quarentena e o destino. O plan_hash cobre o plano em vigor (o reescrito, quando há quarentena) e pode ser reconferido a partir deste registro pela serialização canônica descrita no README. A versão 2 aperta a versão 1 em dois pontos: os caminhos são urn:ads:common:abspath:2 (sem nome de dispositivo nem nome curto do Windows) e a estimativa vai de 0 a 9007199254740991 (2^53 - 1), o maior inteiro que todo leitor do contrato representa sem perda.
 */
export type RecordActionPlanV2 = {
  version: 2;
  action_id: CommonIdV1;
  plan_hash: CommonSha256V1;
  operation: "fs.delete" | "fs.delete_recursive" | "fs.move" | "fs.overwrite" | "fs.clean_untracked";
  work_root: CommonAbspathV2;
  destination: CommonAbspathV2 | null;
  /**
   * @minItems 1
   * @maxItems 10000
   */
  targets: [
    {
      path: CommonAbspathV2;
      pattern: string | null;
      repo_root: boolean;
    },
    ...{
      path: CommonAbspathV2;
      pattern: string | null;
      repo_root: boolean;
    }[]
  ];
  estimate: {
    items: number;
    bytes: number;
  } | null;
  verdict: {
    decision: "allowed" | "requires_approval" | "denied";
    risk: CommonRiskV1;
    /**
     * @maxItems 1000
     */
    reasons: {
      rule: CommonActionRuleV1;
      subject: string;
    }[];
  };
  quarantined: boolean;
};
/**
 * Caminho absoluto normalizado. Caminho absoluto literal, já normalizado, no estilo Windows (unidade em maiúscula e barra invertida) ou POSIX (barra normal): um separador só, sem separador no fim (salvo a raiz), sem componente '.' ou '..', sem variável ($ ou %), sem til no começo de componente, sem curinga e sem caminho de rede. A versão 2 recusa também, no estilo Windows, o que é apelido de outro caminho: componente que é nome de dispositivo (CON, PRN, AUX, NUL, COM0 a COM9, LPT0 a LPT9 e os mesmos com ¹, ² ou ³, com qualquer extensão) e nome curto 8.3 (til seguido de dígitos até o fim do nome ou até um ponto).
 */
export type CommonAbspathV2 = string;
/**
 * Regra do portão de ações. Código estável de uma regra do portão de ações que disparou num plano: palavras minúsculas com sublinhado e, quando a regra tem um detalhe, um ponto e o detalhe (protected.user_home). A lista dos códigos em uso está no README; código novo não muda a versão.
 */
export type CommonActionRuleV1 = string;
/**
 * Classe do dado. Classe de sensibilidade de um dado: public, internal, private ou secret. Segredo nunca sai da máquina.
 */
export type CommonDataClassV1 = "public" | "internal" | "private" | "secret";

/**
 * Resposta de harness.list. Resposta JSON-RPC 2.0 aceita de harness.list. Lista as ferramentas ligadas e os apelidos de pasta. A versão 2 acrescenta os apelidos das pastas indisponíveis na partida, omitidos quando não há nenhuma. Só nomes; nunca inclui programa, argumentos, ambiente ou caminho.
 */
export interface CommandHarnessListResponseV2 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    harnesses: CommonIdV1[];
    /**
     * Apelidos disponíveis para abrir uma sessão.
     */
    workdir_aliases: CommonIdV1[];
    /**
     * Apelidos cujos caminhos estavam inacessíveis ou não resolviam para uma pasta na partida.
     *
     * @minItems 1
     */
    missing_workdir_aliases?: [CommonIdV1, ...CommonIdV1[]];
  };
}
/**
 * Resposta de queue.get. Resposta aceita de queue.get: estado da fila, política vigente registrada no histórico e tarefas da fila. A política é null se nunca foi registrada. Com uma tarefa em execução, traz também o id da sessão dela. A versão 3 acrescenta tasks e more_tasks.
 */
export interface CommandQueueGetResponseV3 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    queue_id: CommonIdV1;
    state: "stopped" | "enabled";
    policy: CommonQueuePolicyV1 | null;
    running_session_id?: CommonIdV11;
    /**
     * O núcleo desistiu de repetir um trabalho da fila que falhou; ausente nos demais casos. queue.start aceito tenta de novo, assim como o reinício do núcleo.
     */
    halted?: {
      /**
       * `dispatch`: a próxima tarefa não é entregue. `recovery`: as tarefas em running do reinício não foram conferidas e nada é entregue.
       */
      stage: "dispatch" | "recovery";
      /**
       * Código JSON-RPC do último erro.
       */
      code: number;
    };
    /**
     * Tarefas da fila até o limite do núcleo: a que está em running, depois as em queued na ordem de criação, depois as demais, da criada por último à mais antiga.
     *
     * @maxItems 1000
     */
    tasks: {
      id: CommonIdV1;
      /**
       * Texto da tarefa; null quando o evento de criação, anterior à :4, não o registrava.
       */
      title: CommonQueueTaskTitleV1 | null;
      workspace_alias: CommonWorkdirAliasV1;
      /**
       * Ferramenta da tarefa; null quando o evento de criação, anterior à :4, não a registrava.
       */
      tool: CommonIdV1 | null;
      state: CommonQueueTaskStateV1;
      /**
       * Motivo registrado da falha; só em failed, e ausente quando o histórico não o traz. `task_text_not_sent`: o texto da tarefa não chegou inteiro à sessão aberta para ela.
       */
      failure?: "task_text_not_sent";
    }[];
    /**
     * O limite do núcleo deixou tarefas fora de tasks.
     */
    more_tasks: boolean;
  };
}
/**
 * Limites da fila. Limites de admissão e prazo de confirmação da sessão pelo host.
 */
export interface CommonQueuePolicyV1 {
  attempt_limit: number;
  admission_limit: number;
  window_seconds: number;
  window_admissions: number;
  manual_window_admissions: number;
  bug_rule_window_admissions: number;
  clock_skew_seconds: number;
  clock_rewind_seconds: number;
  host_confirm_seconds: number;
}
/**
 * Resposta de queue.configured. Resposta JSON-RPC 2.0 aceita de queue.configured: o id da fila que o núcleo serve, para a interface não depender do arquivo de identidades. Não diz se a fila já foi criada; queue.get diz. A recusa volta como command.response:2 com error.
 */
export interface CommandQueueConfiguredResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    queue_id: CommonIdV1;
  };
}
/**
 * Resposta de usage.get. Resposta JSON-RPC 2.0 aceita de usage.get: por ferramenta, os perfis com os metadados de status permitidos (nunca a pasta de configuração nem credencial) e a última janela de cota observada, mais o estado do guarda de gasto mensal em micro-dólares. Sem fontes ligadas, tools é vazio e budget é null. A recusa volta como command.response:2 com error.
 */
export interface CommandUsageGetResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * Uma entrada por harness, sem repetição; em cada uma, um perfil por account_alias. O JSON Schema não expressa unicidade por campo: o núcleo recusa a resposta com chave repetida.
     */
    tools: {
      harness: CommonIdV1;
      profiles: {
        account_alias: CommonIdV1;
        /**
         * true só com login observado. false sem auth_method, provider e plan_type quer dizer que o login não foi observado, e não que a conta está desconectada.
         */
        logged_in: boolean;
        auth_method?: CommonIdV1;
        provider?: CommonIdV1;
        plan_type?: CommonIdV1;
        /**
         * Janela de cota da última observação do perfil; null quando nunca observada.
         */
        quota: {
          five_hour_pct: number | null;
          weekly_pct: number | null;
        } | null;
      }[];
    }[];
    /**
     * Estado do guarda de gasto no mês corrente; null quando o núcleo não tem guarda ligado.
     */
    budget: {
      month: string;
      enabled: boolean;
      monthly_cap_micro_usd: number | null;
      /**
       * Total liquidado no mês; pode passar do teto, porque a liquidação soma o custo real sem limitá-lo ao teto. O valor máximo quer dizer esse total ou mais.
       */
      spent_micro_usd: number;
    } | null;
  };
}
/**
 * Resposta de inbox.get. Resposta JSON-RPC 2.0 aceita de inbox.get: o registro de contagens que o gravador da caixa deixou, ou null quando ele falta, não pode ser lido, foge do contrato ou é antigo demais. A recusa volta como command.response:2 com error.
 */
export interface CommandInboxGetResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * null quando não há contagem que valha mostrar.
     */
    counts: RecordInboxCountsV1 | null;
  };
}
/**
 * Contagens da caixa de entrada do dono. Quantos itens abertos a caixa de entrada tem, por urgência e por idade, na data local de quem contou. Só números e nomes de prioridade: o texto, o id e as datas dos itens nunca entram. O gravador da caixa escreve este arquivo e o núcleo só o lê. As contagens de by_priority mais other_priority somam open, e as de by_age também; overdue e due_soon contam itens que já estão numa prioridade.
 */
export interface RecordInboxCountsV1 {
  version: 1;
  counted_at: CommonTimestampV1;
  /**
   * Total de itens abertos.
   */
  open: number;
  /**
   * Uma entrada por prioridade configurada, na ordem de exibição, inclusive as zeradas.
   *
   * @maxItems 64
   */
  by_priority: {
    priority: CommonIdV1;
    count: number;
  }[];
  /**
   * Itens com prioridade que saiu da configuração.
   */
  other_priority: number;
  /**
   * Itens com prazo antes da data da contagem.
   */
  overdue: number;
  /**
   * Itens que vencem em até due_soon_days dias, contando o dia da contagem.
   */
  due_soon: number;
  due_soon_days: number;
  by_age: {
    /**
     * Criados no dia da contagem.
     */
    today: number;
    /**
     * Criados há no máximo recent_days dias, sem o dia da contagem.
     */
    recent: number;
    /**
     * Criados há mais de recent_days dias.
     */
    older: number;
    /**
     * Sem data de criação válida.
     */
    undated: number;
  };
  recent_days: number;
}
/**
 * Resposta de approval.list. Resposta JSON-RPC 2.0 aceita de approval.list: as ações que aguardam a resposta do dono, da mais antiga à mais nova, cada uma com a aprovação pedida, o registro do plano como o portão o julgou (alvos como pedidos, destino, quarentena, estimativa e regras), os efeitos concretos que o ensaio achou (record.action-effects:1, com o hash que a aprovação compromete; null quando não há registro legível), o código da recusa do ensaio (effects_error, ou null) e os motivos pelos quais a API não a deixa aprovar (not_approvable; vazio quando é aprovável). O campo more indica que o limite de itens ou de bytes deixou outra ação listável para depois. O campo unreadable conta os pedidos pendentes com histórico ilegível que a listagem deixou de fora até onde chegou (todos quando more é false); os ids ficam no log do daemon e approval.close os fecha. A versão 2 acrescentou effects, effects_hash, effects_error e more, e os motivos effects_refused, effects_unreadable e effects_not_listed; a versão 3 acrescentou unreadable e a versão 4 acrescenta policy_changed quando a política vigente impede a aprovação. A recusa volta como command.response:2 com error.
 */
export interface CommandApprovalListResponseV4 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * @maxItems 1000
     */
    approvals: {
      action_id: CommonIdV1;
      approval_id: CommonIdV1;
      plan_hash: CommonSha256V1;
      risk: CommonRiskV1;
      summary: string;
      requested_at: CommonTimestampV1;
      expires_at: CommonTimestampV1;
      /**
       * @maxItems 8
       */
      not_approvable:
        | []
        | [
            | "estimate_unknown"
            | "wildcard_target"
            | "definitive_recursive_delete"
            | "restore_from_manifest"
            | "effects_refused"
            | "effects_unreadable"
            | "effects_not_listed"
            | "policy_changed"
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ]
        | [
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            ),
            (
              | "estimate_unknown"
              | "wildcard_target"
              | "definitive_recursive_delete"
              | "restore_from_manifest"
              | "effects_refused"
              | "effects_unreadable"
              | "effects_not_listed"
              | "policy_changed"
            )
          ];
      plan: RecordActionPlanV2;
      effects_hash: CommonSha256V1 | null;
      effects: RecordActionEffectsV1 | null;
      effects_error: string | null;
    }[];
    /**
     * Indica que o limite de itens ou de bytes deixou outra ação listável para depois.
     */
    more: boolean;
    /**
     * Pedidos pendentes com histórico ilegível deixados fora da listagem até onde ela chegou; com more false, todos os que estão pendentes.
     */
    unreadable: number;
  };
}
/**
 * Efeitos concretos de uma ação. O que o ensaio de uma ação achou no disco e o que a execução vai fazer, alvo por alvo: o caminho, o efeito, onde a quarentena guarda o alvo ou de onde a restauração o tira, e cada entrada da árvore (nomes abaixo do alvo, tipo, tamanho de arquivo e identidade no volume). Na restauração, manifest é o resumo dos bytes do manifesto de onde vieram os pares; um item do manifesto que não está mais na quarentena aparece sem entradas. É o que a aprovação cobre: a execução refaz o ensaio e recusa antes de tocar o disco se achar outro registro. O tamanho é limitado pelo parâmetro max_effects_bytes do executor.
 */
export interface RecordActionEffectsV1 {
  version: 1;
  action_id: CommonIdV1;
  plan_hash: CommonSha256V1;
  manifest: CommonSha256V1 | null;
  /**
   * @minItems 1
   */
  steps: [
    {
      target: CommonAbspathV2;
      effect: "quarantine" | "restore" | "delete" | "delete_recursive";
      stored: CommonAbspathV2 | null;
      entries: {
        /**
         * @maxItems 128
         */
        path: string[];
        kind: "dir" | "file" | "link";
        bytes: number;
        id: string;
      }[];
    },
    ...{
      target: CommonAbspathV2;
      effect: "quarantine" | "restore" | "delete" | "delete_recursive";
      stored: CommonAbspathV2 | null;
      entries: {
        /**
         * @maxItems 128
         */
        path: string[];
        kind: "dir" | "file" | "link";
        bytes: number;
        id: string;
      }[];
    }[]
  ];
}
/**
 * Resposta de organize.plan. Resposta JSON-RPC 2.0 aceita de organize.plan: o plano em ensaio (dry_run verdadeiro, nenhum item consentido). A recusa volta como command.response:2 com error.
 */
export interface CommandOrganizePlanResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: RecordOrganizePlanV1;
}
/**
 * Plano de organização de uma pasta. Proposta de mover os arquivos de uma pasta escolhida para subpastas por categoria. Cada movimento traz a origem, o destino, o local da cópia de segurança e o consentimento daquele item. Todos os caminhos são relativos à pasta escolhida (root); nenhum sai dela. Com dry_run verdadeiro nenhum item pode estar consentido, e só um plano com dry_run falso e itens consentidos é executável. Os itens recusados no planejamento ficam em skipped, com o motivo.
 */
export interface RecordOrganizePlanV1 {
  version: 1;
  plan_id: CommonUlidV1;
  created_at: CommonTimestampV1;
  root: CommonAbspathV2;
  dry_run: boolean;
  /**
   * @maxItems 10000
   */
  moves: {
    /**
     * Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
     */
    source: string;
    /**
     * Caminho relativo à pasta escolhida, com barra normal, sem raiz, sem segmento vazio, em que cada segmento obedece às regras de um nome só (entry_name).
     */
    destination: string;
    /**
     * Caminho relativo à pasta escolhida, com barra normal, sem raiz, sem segmento vazio, em que cada segmento obedece às regras de um nome só (entry_name).
     */
    backup: string;
    /**
     * Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
     */
    category: string;
    consent: boolean;
  }[];
  /**
   * @maxItems 10000
   */
  skipped: {
    /**
     * Nome de um item listado e recusado, que nunca vira caminho: sem separador, sem dois-pontos, sem caractere de controle, e diferente de '.' e '..'.
     */
    name: string;
    reason: "directory" | "symlink" | "special" | "hidden" | "unsafe_name" | "name_conflict";
  }[];
}
/**
 * Resposta de organize.apply. Resposta JSON-RPC 2.0 aceita de organize.apply: o que foi movido, cada item com a cópia de segurança feita antes e conferido depois. Uma aplicação que parou no meio volta como command.response:2 com error e, em error.data, o mesmo resultado parcial (moved, failed, not_attempted).
 */
export interface CommandOrganizeApplyResponseV1 {
  jsonrpc: "2.0";
  id: CommonUlidV1;
  result: {
    /**
     * @maxItems 10000
     */
    moved: {
      source: string;
      destination: string;
      backup: string;
    }[];
    failed: string | null;
    /**
     * @maxItems 10000
     */
    not_attempted: string[];
  };
}
/**
 * Envelope de evento. Envelope único de todo evento: fato gravado só-anexo, numerado por stream, com autor, causa e classe do dado. Cada tipo de evento estende este envelope e fixa type, stream e data.
 */
export interface EventEnvelopeV1 {
  id: CommonUlidV1;
  type: string;
  ts: CommonTimestampV1;
  stream: string;
  seq: number;
  actor: CommonActorV1;
  cause: CommonUlidV1 | null;
  data_class: CommonDataClassV1;
  data: {};
}
/**
 * Autor de um fato. Quem causou um evento ou uma decisão: um aparelho, um agente de IA ou o próprio daemon.
 */
export interface CommonActorV1 {
  kind: "device" | "agent" | "daemon";
  id: CommonIdV1;
}
