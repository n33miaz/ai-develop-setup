import { useRef, useState } from 'react'
import type { HarnessCatalog } from '../api'
import { CommandRefusal, type queueApprovals } from '../api/queueApprovals'
import { isQueueTaskTitle, isWorkdirAlias } from '../api/wire'
import {
  CAPACITY_EXCEEDED,
  HARNESS_NOT_CONFIGURED,
  INTERNAL_ERROR,
  METHOD_NOT_FOUND,
  QUEUE_ALREADY_CREATED,
  QUEUE_ALREADY_ENABLED,
  QUEUE_NOT_CONFIGURED,
  QUEUE_NOT_CREATED,
  QUEUE_NOT_FOUND,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { useT, type MessageKey } from '../i18n'
import { Panel } from './Panel'
import styles from './Panel.module.css'
import { usePanelRequest, type Refusals } from './usePanelRequest'

type Api = ReturnType<typeof queueApprovals>
type Queue = Awaited<ReturnType<Api['get']>>
type Policy = NonNullable<Queue['policy']>

/** Ordem em que os limites aparecem. */
const limits: readonly (keyof Policy)[] = [
  'attempt_limit',
  'admission_limit',
  'window_seconds',
  'window_admissions',
  'manual_window_admissions',
  'bug_rule_window_admissions',
  'clock_skew_seconds',
  'clock_rewind_seconds',
  'host_confirm_seconds',
]
type Task = Queue['tasks'][number]

/** A ação que cada estado oferece. */
const stateActions = { missing: 'create', stopped: 'start', enabled: 'stop' } as const
type Action = 'add' | (typeof stateActions)[keyof typeof stateActions]

const refusals: Refusals = {
  [QUEUE_NOT_CONFIGURED]: 'queue.unconfigured',
  [QUEUE_NOT_FOUND]: 'queue.notFound',
  [QUEUE_NOT_CREATED]: 'queue.notCreated',
  [HARNESS_NOT_CONFIGURED]: 'queue.executor',
  [QUEUE_ALREADY_CREATED]: 'queue.alreadyCreated',
  [QUEUE_ALREADY_ENABLED]: 'queue.alreadyEnabled',
}

const addRefusals: Refusals = {
  ...refusals,
  [CAPACITY_EXCEEDED]: 'queue.addLimit',
  [QUEUE_NOT_CREATED]: 'queue.missing',
  [INTERNAL_ERROR]: 'controls.failed',
}

/** Recusas de uma tarefa que desmentem o estado mostrado. */
const outdated: readonly number[] = [QUEUE_NOT_CONFIGURED, QUEUE_NOT_FOUND, QUEUE_NOT_CREATED]

const discoveryRefusals: Refusals = {
  [QUEUE_NOT_CONFIGURED]: 'queue.unconfigured',
  [METHOD_NOT_FOUND]: 'queue.discoveryUnsupported',
}

function TaskList({ tasks, more }: { tasks: readonly Task[]; more: boolean }) {
  const t = useT()
  if (tasks.length === 0) return <p>{t('queue.noTasks')}</p>
  return (
    <>
      <p>{t('queue.tasks')}</p>
      <ul aria-label={t('queue.tasks')} className={styles.profiles}>
        {tasks.map((task) => (
          <li key={task.id}>
            <p>
              <bdi>{task.title ?? t('queue.taskUntitled', { value: task.id })}</bdi>
            </p>
            <div>{t('queue.taskState', { value: t(`queue.task.${task.state}`) })}</div>
            {task.failure && <div>{t(`queue.failure.${task.failure}`)}</div>}
            <div>
              {t('queue.taskFolder')}: {task.workspace_alias}
            </div>
            {task.tool && (
              <div>
                {t('queue.taskTool')}: {task.tool}
              </div>
            )}
          </li>
        ))}
      </ul>
      {more && <p>{t('queue.moreTasks')}</p>}
    </>
  )
}

interface ChoiceProps {
  label: MessageKey
  value: string
  options: readonly string[]
  onChoose: (value: string) => void
}

function Choice({ label, value, options, onChoose }: ChoiceProps) {
  const t = useT()
  return (
    <label>
      {t(label)}{' '}
      <select
        required
        value={value}
        onChange={(event) => {
          onChoose(event.target.value)
        }}
      >
        <option value="">{t('queue.choose')}</option>
        {options.map((option) => (
          <option key={option}>{option}</option>
        ))}
      </select>
    </label>
  )
}

export function QueuePanel({
  api,
  catalog = null,
  readOnly = false,
}: {
  api: Api
  catalog?: HarnessCatalog | null
  readOnly?: boolean
}) {
  const t = useT()
  // Losing the connection unmounts the panel; the unconfirmed task comes back filled in.
  const [unconfirmed, setUnconfirmed] = useState(() => api.unconfirmedAdd())
  const [id, setId] = useState(unconfirmed?.queue_id ?? '')
  const [queue, setQueue] = useState<Queue | 'missing'>()
  const [title, setTitle] = useState(unconfirmed?.title ?? '')
  const [folder, setFolder] = useState(unconfirmed?.workspace_alias ?? '')
  const [tool, setTool] = useState(unconfirmed?.tool ?? '')
  const [discoveryNotice, setDiscoveryNotice] = useState<MessageKey>()
  const [configured, setConfigured] = useState<string>()
  const panel = usePanelRequest()
  const { busy, message, setMessage } = panel

  const discovery = useRef<'idle' | 'pending' | 'reopened' | 'done'>('idle')

  // A reopen during discovery permits one retry if the pending request fails.
  function askConfigured() {
    if (discovery.current === 'done' || discovery.current === 'reopened') return
    if (discovery.current === 'pending') {
      discovery.current = 'reopened'
      return
    }
    discovery.current = 'pending'
    api.configured().then(
      (queueId) => {
        discovery.current = 'done'
        setConfigured(queueId)
        setId((current) => current || queueId)
        setDiscoveryNotice(undefined)
      },
      (error: unknown) => {
        setDiscoveryNotice(
          (error instanceof CommandRefusal ? discoveryRefusals[error.code] : undefined) ??
            'queue.discoveryFailed',
        )
        const reopened = discovery.current === 'reopened'
        discovery.current = 'idle'
        if (reopened) askConfigured()
      },
    )
  }

  function ask(action?: Action) {
    if (busy) return
    const text = title.trim().replace(/\s+/g, ' ')
    if (action === 'add' && !isQueueTaskTitle(text)) {
      setMessage('queue.taskTitleInvalid')
      return
    }
    // A query keeps the old state, marked as being updated; the other actions make it wrong.
    if (action && action !== 'add') setQueue(undefined)
    void panel.run(
      action === 'add'
        ? async () => {
            await api.add({ queue_id: id, title: text, workspace_alias: folder, tool })
            setTitle((current) => (current === title ? '' : current))
            setUnconfirmed(api.unconfirmedAdd())
          }
        : action && (() => api[action](id)),
      async () => {
        setQueue(await api.get(id))
      },
      (code, saved) => {
        const missing = !action && code === QUEUE_NOT_CREATED
        if (!action) setQueue(missing ? 'missing' : undefined)
        if (missing) return null
        if (saved) {
          // The state on the screen predates the change.
          setQueue(undefined)
          return 'queue.savedRefreshFailed'
        }
        if (action !== 'add') return refusals[code]
        setUnconfirmed(api.unconfirmedAdd())
        if (outdated.includes(code)) setQueue(undefined)
        return addRefusals[code]
      },
    )
  }

  const tools = catalog?.harnesses ?? []
  const reported = catalog?.workdir_aliases ?? []
  // The core also reports aliases that `queue.add` refuses, such as `Docs` and `team:docs`.
  const folders = reported.filter(isWorkdirAlias)
  const unavailable =
    tools.length > 0 && reported.length > 0
      ? 'queue.addFoldersIncompatible'
      : 'queue.addUnavailable'
  const canAdd = tools.length > 0 && folders.length > 0

  const state = queue === 'missing' ? queue : queue?.state
  const created = queue === 'missing' ? undefined : queue
  const action = state && stateActions[state]

  return (
    <Panel
      panel={panel}
      heading={t('queue.heading')}
      stale={queue !== undefined}
      notice={
        message === 'queue.notFound' && configured
          ? t('queue.notFoundConfigured', { value: configured })
          : undefined
      }
      onOpen={() => {
        askConfigured()
        if (queue) ask()
      }}
      onRefresh={ask}
      field={
        <label>
          {t('queue.id')}{' '}
          <input
            required
            pattern={'[a-zA-Z0-9._:\\-]{1,64}'}
            maxLength={64}
            value={id}
            readOnly={busy}
            aria-disabled={busy}
            onChange={(event) => {
              setId(event.target.value)
              setMessage(null)
              setQueue(undefined)
            }}
          />
        </label>
      }
    >
      {configured && <p>{t('queue.configured', { value: configured })}</p>}
      {discoveryNotice && discoveryNotice !== message && <p role="alert">{t(discoveryNotice)}</p>}
      {unconfirmed && <p role="alert">{t('queue.addUnconfirmed', { value: unconfirmed.title })}</p>}
      {state && <p>{t(`queue.${state}`)}</p>}
      {created?.running_session_id && (
        <p>{t('queue.runningSession', { value: created.running_session_id })}</p>
      )}
      {created && <TaskList tasks={created.tasks} more={created.more_tasks} />}
      {created && !created.policy && <p>{t('queue.limitsNotRecorded')}</p>}
      {created?.policy && (
        <>
          <p>{t('queue.limits')}</p>
          <ul>
            {limits.map((limit) => (
              <li key={limit}>{t(`queue.${limit}`, { value: String(created.policy?.[limit]) })}</li>
            ))}
          </ul>
        </>
      )}
      {!readOnly && action && (
        <div className={styles.picker}>
          <button
            key={action}
            aria-disabled={busy}
            onClick={() => {
              ask(action)
            }}
          >
            {t(`queue.${action}`)}
          </button>
        </div>
      )}
      {!readOnly && created && !canAdd && <p>{t(unavailable)}</p>}
      {!readOnly && created && canAdd && (
        <form
          className={styles.picker}
          onSubmit={(event) => {
            event.preventDefault()
            ask('add')
          }}
        >
          <label>
            {t('queue.taskTitle')}{' '}
            <input
              required
              value={title}
              onChange={(event) => {
                setTitle(event.target.value)
              }}
            />
          </label>
          <Choice label="queue.taskFolder" value={folder} options={folders} onChoose={setFolder} />
          <Choice label="queue.taskTool" value={tool} options={tools} onChoose={setTool} />
          <button aria-disabled={busy}>{t('queue.add')}</button>
        </form>
      )}
    </Panel>
  )
}
