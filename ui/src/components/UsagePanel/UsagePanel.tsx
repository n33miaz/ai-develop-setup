import { useId } from 'react'
import type {
  CommandUsageGetResponseV1,
  EventRoutingProposedV2,
  RecordUsageEventV1,
} from '../../api/contracts'
import { useT, type MessageKey } from '../../i18n'
import { PanelFrame } from '../Panel'
import styles from '../Panel.module.css'
import own from './UsagePanel.module.css'

export interface UsageTool {
  harness: string
  /** Sem a próxima conta, o seletor e o aviso de troca desativada não aparecem. */
  nextAccount?: string
  profiles: readonly {
    alias: string
    quota: RecordUsageEventV1['quota_window_after']
    signedIn?: boolean
    plan?: string
  }[]
  taskBudget?: { task: string; remainingUsd: number }
  proposal?: Pick<EventRoutingProposedV2['data'], 'account_alias' | 'model' | 'provider'>
}

export type UsageBudget = NonNullable<CommandUsageGetResponseV1['result']['budget']>

/** `ready`: não há consulta em curso e os valores mostrados são os da última resposta. */
export type UsageQueryState = 'ready' | 'loading' | 'failed' | 'unavailable'

const NOTICE: Record<Exclude<UsageQueryState, 'ready'>, MessageKey> = {
  loading: 'controls.loading',
  failed: 'controls.failed',
  unavailable: 'usage.unavailable',
}

const windows = [
  ['five_hour_pct', 'usage.fiveHour'],
  ['weekly_pct', 'usage.weekly'],
] as const satisfies readonly (readonly [
  keyof NonNullable<RecordUsageEventV1['quota_window_after']>,
  MessageKey,
])[]

const CENT = 10_000

/** Valor positivo abaixo de um centavo não vira zero; o maior inteiro seguro quer dizer "isto ou mais". */
function usd(locale: string, micro: number) {
  const format = (value: number) =>
    new Intl.NumberFormat(locale, { style: 'currency', currency: 'USD' }).format(value / 1_000_000)
  if (micro > 0 && micro < CENT) return `<${format(CENT)}`
  return micro >= Number.MAX_SAFE_INTEGER ? `≥${format(micro)}` : format(micro)
}

function MonthlyBudget({ budget }: { budget: UsageBudget }) {
  const t = useT()
  const values = {
    month: budget.month,
    spent: usd(t.locale, budget.spent_micro_usd),
    cap: usd(t.locale, budget.monthly_cap_micro_usd ?? 0),
  }
  return (
    <p>
      {!budget.enabled
        ? t('usage.monthOff', values)
        : budget.monthly_cap_micro_usd === null
          ? t('usage.monthNoCap', values)
          : t('usage.monthBudget', values)}
    </p>
  )
}

function ToolUsage({ tool }: { tool: UsageTool }) {
  const t = useT()
  const id = useId()
  const percent = new Intl.NumberFormat(t.locale, {
    style: 'percent',
    maximumFractionDigits: 1,
  })
  return (
    <section className={styles.tool} aria-labelledby={id}>
      <h2 id={id}>{tool.harness}</h2>
      {tool.nextAccount !== undefined && (
        <>
          <div className={styles.picker}>
            <label htmlFor={id + '-picker'}>{t('usage.picker', { harness: tool.harness })}</label>
            <select
              id={id + '-picker'}
              value={tool.nextAccount}
              disabled
              aria-describedby={id + '-switch'}
            >
              {tool.profiles.map(({ alias }) => (
                <option key={alias} value={alias}>
                  {alias === tool.nextAccount ? t('usage.next', { alias }) : alias}
                </option>
              ))}
            </select>
          </div>
          <p id={id + '-switch'}>{t('usage.switchDisabled')}</p>
        </>
      )}
      <ul className={styles.profiles}>
        {tool.profiles.map(({ alias, quota, signedIn, plan }) => (
          <li key={alias}>
            <h3>{alias}</h3>
            {signedIn !== undefined && (
              <p>
                {signedIn ? t('usage.signedIn') : t('usage.signedOut')}
                {plan ? ` · ${t('usage.plan', { plan })}` : ''}
              </p>
            )}
            <dl className={own.quota}>
              {windows.map(([field, label]) => {
                const observed = quota?.[field]
                const used = observed == null ? null : Math.min(100, Math.max(0, observed))
                return (
                  <div key={field}>
                    <dt>{t(label)}</dt>
                    <dd>
                      {used == null
                        ? t('usage.noObservation')
                        : t('usage.quota', {
                            used: percent.format(used / 100),
                            remaining: percent.format((100 - used) / 100),
                          })}
                    </dd>
                  </div>
                )
              })}
            </dl>
          </li>
        ))}
      </ul>
      {tool.taskBudget && (
        <p>
          {t('usage.taskBudget', {
            task: tool.taskBudget.task,
            amount: new Intl.NumberFormat(t.locale, {
              style: 'currency',
              currency: 'USD',
            }).format(tool.taskBudget.remainingUsd),
          })}
        </p>
      )}
      {tool.proposal && (
        <p>
          {t('usage.proposal', {
            alias: tool.proposal.account_alias ?? t('usage.noProfile'),
            model: tool.proposal.model,
            provider: tool.proposal.provider,
          })}
        </p>
      )}
    </section>
  )
}

export function UsagePanel({
  tools,
  budget = null,
  state = tools === null ? 'unavailable' : 'ready',
  onOpen,
}: {
  tools: readonly UsageTool[] | null
  budget?: UsageBudget | null
  state?: UsageQueryState
  /** Chamado a cada abertura do painel, para a tela buscar dados novos. */
  onOpen?: () => void
}) {
  const t = useT()
  const heading = t('usage.heading')
  return (
    <PanelFrame heading={heading} onOpen={onOpen} role="region" aria-label={heading} tabIndex={0}>
      {state !== 'ready' && (
        <p role={state === 'failed' ? 'alert' : 'status'}>{t(NOTICE[state])}</p>
      )}
      {tools !== null && (
        <>
          {tools.length === 0 && budget === null && <p>{t('usage.empty')}</p>}
          {tools.map((tool) => (
            <ToolUsage key={tool.harness} tool={tool} />
          ))}
          {budget && <MonthlyBudget budget={budget} />}
        </>
      )}
    </PanelFrame>
  )
}
