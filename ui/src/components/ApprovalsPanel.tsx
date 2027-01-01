import { useId, useState } from 'react'
import type { queueApprovals } from '../api/queueApprovals'
import {
  APPROVAL_ALREADY_ANSWERED,
  APPROVAL_NOT_APPROVABLE,
  APPROVAL_NOT_CONFIGURED,
  APPROVAL_NOT_FOUND,
  APPROVAL_OUT_OF_ORDER,
  APPROVAL_POLICY_CHANGED,
  APPROVAL_STALE,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v4.constants'
import { useT } from '../i18n'
import { Panel } from './Panel'
import styles from './Panel.module.css'
import { usePanelRequest, type Refusals } from './usePanelRequest'

type Api = ReturnType<typeof queueApprovals>
type Page = Awaited<ReturnType<Api['list']>>
type Approval = Page['approvals'][number]
type Decision = Parameters<Api['answer']>[0]['decision']

const refusals: Refusals = {
  [APPROVAL_ALREADY_ANSWERED]: 'approvals.stale',
  [APPROVAL_NOT_APPROVABLE]: 'approvals.blocked',
  [APPROVAL_NOT_CONFIGURED]: 'approvals.unconfigured',
  [APPROVAL_NOT_FOUND]: 'approvals.stale',
  [APPROVAL_OUT_OF_ORDER]: 'approvals.clock',
  [APPROVAL_POLICY_CHANGED]: 'approvals.policy',
  [APPROVAL_STALE]: 'approvals.stale',
}

function canApprove({ not_approvable, effects, effects_hash, effects_error }: Approval) {
  return (
    not_approvable.length === 0 &&
    effects !== null &&
    effects_hash !== null &&
    effects_error === null
  )
}

function visibleName(name: string) {
  return name.replace(
    /\p{Bidi_Control}/gu,
    (char) => `[U+${char.charCodeAt(0).toString(16).toUpperCase().padStart(4, '0')}]`,
  )
}

function FileName({ children }: { children: string }) {
  return (
    <code>
      <bdi>{visibleName(children)}</bdi>
    </code>
  )
}

function RecordedEffects({ approval }: { approval: Approval }) {
  const t = useT()
  return (
    <>
      <p>{t(`approvals.${approval.plan.operation}`)}</p>
      <p>{t('approvals.targets')}</p>
      <ul>
        {approval.plan.targets.map((target, index) => (
          <li key={index}>
            <FileName>{target.path}</FileName>
            {target.pattern !== null && (
              <>
                {' '}
                (<FileName>{target.pattern}</FileName>)
              </>
            )}
          </li>
        ))}
      </ul>
      {approval.plan.destination !== null && (
        <p>
          {t('approvals.destination')} <FileName>{approval.plan.destination}</FileName>
        </p>
      )}
      <p>{t(approval.plan.quarantined ? 'approvals.quarantined' : 'approvals.noQuarantine')}</p>
      {approval.effects?.steps.map((step, index) => (
        <div key={index}>
          <p>
            {t(`approvals.${step.effect}`)} <FileName>{step.target}</FileName>
          </p>
          {step.stored !== null && (
            <p>
              {t('approvals.stored')} <FileName>{step.stored}</FileName>
            </p>
          )}
          {step.entries.length > 0 && (
            <ul>
              {step.entries.map((entry, entryIndex) => (
                <li key={entryIndex}>
                  <FileName>{entry.path.join('/') || step.target}</FileName>{' '}
                  {t(`approvals.${entry.kind}`)}{' '}
                  {t('approvals.bytes', { count: String(entry.bytes) })}
                </li>
              ))}
            </ul>
          )}
        </div>
      ))}
      {approval.effects_error && (
        <p>
          {t('approvals.effectsError')} <FileName>{approval.effects_error}</FileName>
        </p>
      )}
      {approval.not_approvable.length > 0 && (
        <ul>
          {approval.not_approvable.map((reason) => (
            <li key={reason}>{t(`approvals.${reason}`)}</li>
          ))}
        </ul>
      )}
    </>
  )
}

export function ApprovalsPanel({ api, readOnly = false }: { api: Api; readOnly?: boolean }) {
  const t = useT()
  const [page, setPage] = useState<Page>()
  const [confirming, setConfirming] = useState<string>()
  const [returning, setReturning] = useState<string>()
  const ids = useId()
  const panel = usePanelRequest()
  const { busy } = panel

  function ask(answer?: Parameters<Api['answer']>[0]) {
    if (busy) return
    setConfirming(undefined)
    setReturning(undefined)
    // A reload keeps the old list, marked as being updated; an answer makes it wrong.
    if (answer) setPage(undefined)
    void panel.run(
      answer && (() => api.answer(answer)),
      async () => {
        setPage(await api.list())
      },
      (code, saved) => {
        setPage(undefined)
        return saved ? 'approvals.savedRefreshFailed' : refusals[code]
      },
    )
  }

  function respond(approval: Approval, decision: Decision) {
    const { action_id, approval_id, plan_hash } = approval
    if (decision === 'approve' && (confirming !== approval_id || !canApprove(approval))) return
    ask({ action_id, approval_id, plan_hash, decision })
  }

  return (
    <Panel
      panel={panel}
      heading={t('approvals.heading')}
      stale={page !== undefined}
      onOpen={ask}
      onRefresh={ask}
    >
      {page?.more && <p>{t('approvals.more')}</p>}
      {page !== undefined && page.unreadable > 0 && (
        <p>{t('approvals.unreadable', { count: String(page.unreadable) })}</p>
      )}
      {page?.approvals.length === 0 && page.unreadable === 0 && <p>{t('approvals.empty')}</p>}
      {page?.approvals.map((approval, index) => {
        const confirmingThis = confirming === approval.approval_id
        const approvable = canApprove(approval)
        const summaryId = `${ids}${String(index)}-summary`
        const confirmationId = `${ids}${String(index)}-confirmation`
        const described = confirmingThis ? `${summaryId} ${confirmationId}` : summaryId
        return (
          <article className={styles.tool} key={approval.approval_id} aria-labelledby={summaryId}>
            <h2 id={summaryId}>
              <bdi>{visibleName(approval.summary)}</bdi>
            </h2>
            {!readOnly && approvable && (
              // Always takes its space, so the buttons below stay in place.
              <p className={styles.confirmation}>
                <span id={confirmationId} role="status">
                  {confirmingThis && t('approvals.confirm')}
                </span>
                <span aria-hidden>{t('approvals.confirm')}</span>
              </p>
            )}
            <RecordedEffects approval={approval} />
            {!approvable && <p>{t('approvals.blocked')}</p>}
            {readOnly ? null : confirmingThis ? (
              <div key="confirm" className={styles.picker}>
                <button
                  autoFocus
                  aria-describedby={described}
                  onClick={() => {
                    setReturning(approval.approval_id)
                    setConfirming(undefined)
                  }}
                >
                  {t('approvals.cancel')}
                </button>
                <button
                  aria-describedby={described}
                  onClick={() => {
                    respond(approval, 'approve')
                  }}
                >
                  {t('approvals.confirmButton')}
                </button>
              </div>
            ) : (
              <div key="decide" className={styles.picker}>
                <button
                  autoFocus={returning === approval.approval_id}
                  aria-describedby={described}
                  disabled={!approvable || confirming !== undefined}
                  aria-disabled={busy}
                  onClick={() => {
                    if (!busy) setConfirming(approval.approval_id)
                  }}
                >
                  {t('approvals.approve')}
                </button>
                <button
                  aria-describedby={described}
                  disabled={confirming !== undefined}
                  aria-disabled={busy}
                  onClick={() => {
                    respond(approval, 'deny')
                  }}
                >
                  {t('approvals.deny')}
                </button>
              </div>
            )}
          </article>
        )
      })}
    </Panel>
  )
}
