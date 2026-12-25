import { useRef, useState, type SubmitEvent } from 'react'
import type { OrganizeApi, OrganizePlan } from '../api/organize'
import { useT, type MessageKey } from '../i18n'
import styles from './Panel.module.css'
import { ignoreHeldPress } from './usePanelRequest'

type Status = 'idle' | 'loading' | 'ready' | 'applied' | 'partial'

export function OrganizePlanView({ api }: { api: OrganizeApi }) {
  const t = useT()
  const [root, setRoot] = useState('')
  const [plan, setPlan] = useState<OrganizePlan>()
  const [approved, setApproved] = useState<ReadonlySet<string>>(new Set())
  const [status, setStatus] = useState<Status>('idle')
  const [error, setError] = useState<MessageKey>()
  const [movedCount, setMovedCount] = useState(0)
  const lock = useRef(false)

  async function guarded(task: () => Promise<void>) {
    if (lock.current) return
    lock.current = true
    setError(undefined)
    try {
      await task()
    } catch (failure) {
      setStatus('idle')
      setError(
        failure instanceof Error && failure.name === 'OrganizeRefusal'
          ? 'organize.refused'
          : 'organize.error',
      )
    } finally {
      lock.current = false
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    void guarded(async () => {
      setStatus('loading')
      setPlan(undefined)
      setApproved(new Set())
      const next = await api.requestPlan(root)
      setPlan(next)
      setStatus('ready')
    })
  }

  function toggle(id: string) {
    setApproved((current) => {
      const next = new Set(current)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function apply() {
    if (!plan || approved.size === 0) return
    void guarded(async () => {
      setStatus('loading')
      const outcome = await api.applyPlan({
        plan,
        approvedIds: plan.moves.filter((move) => approved.has(move.id)).map((move) => move.id),
        consent: true,
      })
      setMovedCount(outcome.moved.length)
      setApproved(new Set())
      setStatus(outcome.failed === null ? 'applied' : 'partial')
    })
  }

  const loading = status === 'loading'
  const showPlan = plan !== undefined && (status === 'ready' || status === 'idle')

  return (
    <section className={styles.panel} onKeyDownCapture={ignoreHeldPress}>
      <h2>{t('organize.heading')}</h2>
      <form onSubmit={submit}>
        <label>
          {t('organize.root')}
          <input
            value={root}
            onChange={(event) => {
              setRoot(event.target.value)
            }}
          />
        </label>
        <button
          type="submit"
          className={styles.action}
          disabled={root.trim().length === 0}
          aria-disabled={loading}
        >
          {t('organize.plan')}
        </button>
      </form>
      {loading && <p role="status">{t('organize.loading')}</p>}
      {error && <p role="alert">{t(error)}</p>}
      {status === 'applied' && (
        <p role="status">{t('organize.applied', { count: String(movedCount) })}</p>
      )}
      {status === 'partial' && <p role="alert">{t('organize.partial')}</p>}
      {showPlan && plan.moves.length === 0 && <p>{t('organize.empty')}</p>}
      {showPlan && plan.moves.length > 0 && (
        <>
          <h3>{t('organize.moves')}</h3>
          <ul>
            {plan.moves.map((move) => (
              <li key={move.id}>
                <label>
                  <input
                    type="checkbox"
                    checked={approved.has(move.id)}
                    onChange={() => {
                      toggle(move.id)
                    }}
                    aria-label={t('organize.move', {
                      source: move.source,
                      destination: move.destination,
                    })}
                  />
                  <code>{move.source}</code> → <code>{move.destination}</code>
                </label>
                <p>{t('organize.reason', { reason: move.reason })}</p>
              </li>
            ))}
          </ul>
          <button type="button" disabled={approved.size === 0} onClick={apply}>
            {t('organize.apply')}
          </button>
        </>
      )}
      {showPlan && plan.skipped.length > 0 && (
        <>
          <h3>{t('organize.skipped')}</h3>
          <ul>
            {plan.skipped.map((item, index) => (
              <li key={index}>
                <code>{item.name}</code> ({t(`organize.skip.${item.reason}`)})
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  )
}
