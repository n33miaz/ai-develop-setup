import { useRef, useState, type SubmitEvent } from 'react'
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
import styles from './UsagePanel/UsagePanel.module.css'

type Api = ReturnType<typeof queueApprovals>
type Queue = Awaited<ReturnType<Api['get']>>
type State = Queue['state'] | 'missing'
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
type Action = 'add' | 'create' | 'start' | 'stop'

const refusals: Partial<Record<number, MessageKey>> = {
  [QUEUE_NOT_CONFIGURED]: 'queue.unconfigured',
  [QUEUE_NOT_FOUND]: 'queue.notFound',
  [QUEUE_NOT_CREATED]: 'queue.notCreated',
  [HARNESS_NOT_CONFIGURED]: 'queue.executor',
  [QUEUE_ALREADY_CREATED]: 'queue.alreadyCreated',
  [QUEUE_ALREADY_ENABLED]: 'queue.alreadyEnabled',
}

const addRefusals: typeof refusals = {
  ...refusals,
  [CAPACITY_EXCEEDED]: 'queue.addLimit',
  [QUEUE_NOT_CREATED]: 'queue.missing',
  [INTERNAL_ERROR]: 'controls.failed',
}

/** Recusas de uma tarefa que desmentem o estado mostrado. */
const outdated: readonly number[] = [QUEUE_NOT_CONFIGURED, QUEUE_NOT_FOUND, QUEUE_NOT_CREATED]

const discoveryRefusals: Partial<Record<number, MessageKey>> = {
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

export function QueuePanel({ api, catalog = null }: { api: Api; catalog?: HarnessCatalog | null }) {
  const t = useT()
  // Losing the connection unmounts the panel; the unconfirmed task comes back filled in.
  const [unconfirmed, setUnconfirmed] = useState(() => api.unconfirmedAdd())
  const [id, setId] = useState(unconfirmed?.queue_id ?? '')
  const [state, setState] = useState<State>()
  const [policy, setPolicy] = useState<Queue['policy']>(null)
  const [session, setSession] = useState<string>()
  const [tasks, setTasks] = useState<Task[]>([])
  const [moreTasks, setMoreTasks] = useState(false)
  const [title, setTitle] = useState(unconfirmed?.title ?? '')
  const [folder, setFolder] = useState(unconfirmed?.workspace_alias ?? '')
  const [tool, setTool] = useState(unconfirmed?.tool ?? '')
  const [message, setMessage] = useState<MessageKey>()
  const [discoveryNotice, setDiscoveryNotice] = useState<MessageKey>()
  const [busy, setBusy] = useState(false)
  const [configured, setConfigured] = useState<string>()
  const lock = useRef(false)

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

  function forget() {
    setMessage(undefined)
    setState(undefined)
    setPolicy(null)
    setSession(undefined)
    setTasks([])
    setMoreTasks(false)
  }

  async function run(action?: Action) {
    if (lock.current) return
    const text = title.trim().replace(/\s+/g, ' ')
    if (action === 'add' && !isQueueTaskTitle(text)) {
      setMessage('queue.taskTitleInvalid')
      return
    }
    lock.current = true
    setBusy(true)
    if (action === 'add') setMessage(undefined)
    else forget()
    let changed = false
    try {
      if (action === 'add') {
        await api.add({ queue_id: id, title: text, workspace_alias: folder, tool })
        setTitle((current) => (current === title ? '' : current))
        setUnconfirmed(api.unconfirmedAdd())
      } else if (action) {
        await api[action](id)
      }
      changed = action !== undefined
      const queue = await api.get(id)
      setState(queue.state)
      setPolicy(queue.policy)
      setSession(queue.running_session_id)
      setTasks(queue.tasks)
      setMoreTasks(queue.more_tasks)
      if (action) setMessage('controls.saved')
    } catch (error) {
      if (!action && error instanceof CommandRefusal && error.code === QUEUE_NOT_CREATED) {
        setState('missing')
      } else {
        if (action === 'add' && !changed) {
          setUnconfirmed(api.unconfirmedAdd())
          if (error instanceof CommandRefusal && outdated.includes(error.code)) forget()
        }
        setMessage(
          changed
            ? 'queue.savedRefreshFailed'
            : error instanceof CommandRefusal
              ? ((action === 'add' ? addRefusals : refusals)[error.code] ?? 'controls.refused')
              : 'controls.failed',
        )
      }
    } finally {
      lock.current = false
      setBusy(false)
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    void run()
  }

  const tools = catalog?.harnesses ?? []
  const reported = catalog?.workdir_aliases ?? []
  // The core also reports aliases that `queue.add` refuses, such as `Docs` and `team:docs`.
  const folders = reported.filter(isWorkdirAlias)
  const canAdd = tools.length > 0 && folders.length > 0

  return (
    <details
      className={styles.panel}
      onToggle={(event) => {
        if (event.currentTarget.open) askConfigured()
      }}
    >
      <summary>{t('queue.heading')}</summary>
      <div className={styles.content}>
        <form onSubmit={submit} className={styles.picker}>
          <label>
            {t('queue.id')}{' '}
            <input
              required
              pattern={'[a-zA-Z0-9._:\\-]{1,64}'}
              maxLength={64}
              value={id}
              disabled={busy}
              onChange={(event) => {
                setId(event.target.value)
                forget()
              }}
            />
          </label>
          <button disabled={busy}>{t('controls.refresh')}</button>
        </form>
        {busy && <p role="status">{t('controls.loading')}</p>}
        {configured && <p>{t('queue.configured', { value: configured })}</p>}
        {discoveryNotice && discoveryNotice !== message && <p role="alert">{t(discoveryNotice)}</p>}
        {message && (
          <p role={message === 'controls.saved' ? 'status' : 'alert'}>
            {message === 'queue.notFound' && configured
              ? t('queue.notFoundConfigured', { value: configured })
              : t(message)}
          </p>
        )}
        {unconfirmed && (
          <p role="alert">{t('queue.addUnconfirmed', { value: unconfirmed.title })}</p>
        )}
        {state && <p>{t(`queue.${state}`)}</p>}
        {session && <p>{t('queue.runningSession', { value: session })}</p>}
        {state && state !== 'missing' && <TaskList tasks={tasks} more={moreTasks} />}
        {state && state !== 'missing' && !policy && <p>{t('queue.limitsNotRecorded')}</p>}
        {state && state !== 'missing' && policy && (
          <>
            <p>{t('queue.limits')}</p>
            <ul>
              {limits.map((limit) => (
                <li key={limit}>{t(`queue.${limit}`, { value: String(policy[limit]) })}</li>
              ))}
            </ul>
          </>
        )}
        {state === 'missing' && (
          <button onClick={() => void run('create')}>{t('queue.create')}</button>
        )}
        {state === 'stopped' && (
          <button onClick={() => void run('start')}>{t('queue.start')}</button>
        )}
        {state === 'enabled' && <button onClick={() => void run('stop')}>{t('queue.stop')}</button>}
        {state && state !== 'missing' && !canAdd && (
          <p>
            {t(
              tools.length > 0 && reported.length > 0
                ? 'queue.addFoldersIncompatible'
                : 'queue.addUnavailable',
            )}
          </p>
        )}
        {state && state !== 'missing' && canAdd && (
          <form
            className={styles.picker}
            onSubmit={(event) => {
              event.preventDefault()
              void run('add')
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
            <label>
              {t('queue.taskFolder')}{' '}
              <select
                required
                value={folder}
                onChange={(event) => {
                  setFolder(event.target.value)
                }}
              >
                <option value="">{t('queue.choose')}</option>
                {folders.map((alias) => (
                  <option key={alias}>{alias}</option>
                ))}
              </select>
            </label>
            <label>
              {t('queue.taskTool')}{' '}
              <select
                required
                value={tool}
                onChange={(event) => {
                  setTool(event.target.value)
                }}
              >
                <option value="">{t('queue.choose')}</option>
                {tools.map((harness) => (
                  <option key={harness}>{harness}</option>
                ))}
              </select>
            </label>
            <button>{t('queue.add')}</button>
          </form>
        )}
      </div>
    </details>
  )
}
