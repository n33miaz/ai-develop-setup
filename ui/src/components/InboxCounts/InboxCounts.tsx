import { useId } from 'react'
import type { CommandInboxGetResponseV1 } from '../../api/contracts'
import { useT, type MessageKey } from '../../i18n'
import styles from './InboxCounts.module.css'

/** `null`: não há contagem que valha mostrar. */
export type InboxCountsValue = CommandInboxGetResponseV1['result']['counts'] | 'loading'

// O nome vem da configuração da caixa; fora destes, aparece como foi configurado.
const PRIORITY = new Map<string, MessageKey>([
  ['urgent', 'inbox.urgent'],
  ['high', 'inbox.high'],
  ['normal', 'inbox.normal'],
  ['low', 'inbox.low'],
  ['waiting', 'inbox.waiting'],
])

type Entry = readonly [key: string, label: string, count: number, pressing?: boolean]

function Group({ label, entries }: { label: string; entries: readonly Entry[] }) {
  const id = useId()
  return (
    <div className={styles.group}>
      <h3 id={id}>{label}</h3>
      <dl aria-labelledby={id}>
        {entries.map(([key, name, count, pressing = false]) => (
          <div key={key} data-pressing={pressing && count > 0}>
            <dt>{name}</dt>
            <dd>{count}</dd>
          </div>
        ))}
      </dl>
    </div>
  )
}

export function InboxCounts({ counts }: { counts: InboxCountsValue }) {
  const t = useT()
  const id = useId()
  if (counts === null || counts === 'loading') {
    return (
      <section className={styles.inbox} aria-labelledby={id}>
        <h2 id={id}>{t('inbox.heading')}</h2>
        <p>{t(counts === null ? 'inbox.unavailable' : 'controls.loading')}</p>
      </section>
    )
  }
  const priorities = counts.by_priority.map(({ priority, count }, index): Entry => {
    const label = PRIORITY.get(priority)
    return [`priority:${priority}`, label ? t(label) : priority, count, index === 0]
  })
  const urgency: Entry[] = [
    ...priorities.slice(0, 1),
    ['overdue', t('inbox.overdue'), counts.overdue, true],
    ['due_soon', t('inbox.dueSoon', { days: String(counts.due_soon_days) }), counts.due_soon],
    ...priorities.slice(1),
  ]
  if (counts.other_priority > 0) urgency.push(['other', t('inbox.other'), counts.other_priority])
  // O contrato admite o segundo intercalar, que Date não lê.
  const countedAt = new Intl.DateTimeFormat(t.locale, {
    dateStyle: 'short',
    timeStyle: 'short',
  }).format(new Date(counts.counted_at.replace(/:60(?=[.Z])/, ':59')))
  return (
    <section className={styles.inbox} aria-labelledby={id}>
      <h2 id={id}>{t('inbox.heading')}</h2>
      <p>{t('inbox.summary', { count: String(counts.open), time: countedAt })}</p>
      <Group label={t('inbox.byUrgency')} entries={urgency} />
      <Group
        label={t('inbox.byAge')}
        entries={[
          ['today', t('inbox.today'), counts.by_age.today],
          ['recent', t('inbox.recent', { days: String(counts.recent_days) }), counts.by_age.recent],
          ['older', t('inbox.older'), counts.by_age.older],
          ['undated', t('inbox.undated'), counts.by_age.undated],
        ]}
      />
    </section>
  )
}
