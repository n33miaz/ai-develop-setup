import type { EventDraft, EventSessionActivityChangedV1, SessionEvent, TaskEvent } from '../api'

// O que a barra lateral mostra de cada tarefa e de cada sessão, reconstruído só dos eventos.

/** Estado local da tela: os contratos trazem os eventos da tarefa, não um estado pronto. */
export type TaskState = 'pending' | 'running' | 'done' | 'failed' | 'cancelled'

export type SessionActivity = EventSessionActivityChangedV1['data']['activity']

export interface TaskView {
  id: string
  /** O `title` de `task.created`; ausente quando o evento não o traz. */
  title?: string
  state: TaskState
}

/**
 * Estado local da tela que não vem de evento: o núcleo o informa como resultado de comando ou de
 * assinatura. `closing`: as tentativas automáticas de fechar se esgotaram (`SESSION_CLOSE_PENDING`); `ended`: a
 * assinatura do fluxo terminou (`SUBSCRIPTION_REPLAY_UNAVAILABLE`); `setupFailed`: a preparação falhou após a abertura do terminal.
 */
export type SessionStatus = 'closing' | 'ended' | 'setupFailed'

export interface SessionView {
  id: string
  /** O `display_name` de `session.created`; ausente quando o evento não o traz. */
  displayName?: string
  activity: SessionActivity
  status?: SessionStatus
}

// Um estado por tipo de evento: evento de tarefa novo nos contratos não compila sem entrar aqui.
const TASK_STATE_AFTER: Record<TaskEvent['type'], TaskState> = {
  'urn:ads:event:task.created:1': 'pending',
  'urn:ads:event:task.started:1': 'running',
  'urn:ads:event:task.completed:1': 'done',
  'urn:ads:event:task.failed:1': 'failed',
  'urn:ads:event:task.cancelled:1': 'cancelled',
}

/** As tarefas, na ordem em que nasceram, depois de aplicar os eventos em ordem. */
export function tasksFrom(events: readonly EventDraft<TaskEvent>[]): TaskView[] {
  const tasks = new Map<string, TaskView>()
  for (const event of events) {
    if (event.type === 'urn:ads:event:task.created:1') {
      const { task_id: id, title } = event.data
      tasks.set(id, {
        id,
        state: TASK_STATE_AFTER[event.type],
        ...(title === undefined ? {} : { title }),
      })
      continue
    }
    const task = tasks.get(event.data.task_id)
    if (task) task.state = TASK_STATE_AFTER[event.type]
  }
  return [...tasks.values()]
}

/**
 * As sessões abertas, na ordem em que nasceram. Sessão sem `session.activity_changed` conta como
 * ativa; sessão encerrada sai da lista.
 */
export function sessionsFrom(events: readonly EventDraft<SessionEvent>[]): SessionView[] {
  const sessions = new Map<string, SessionView>()
  for (const event of events) applySessionEvent(sessions, event)
  return [...sessions.values()]
}

export function applySessionEvent(
  sessions: Map<string, SessionView>,
  event: EventDraft<SessionEvent>,
): void {
  const id = event.data.session_id
  switch (event.type) {
    case 'urn:ads:event:session.created:1': {
      const name = event.data.display_name
      sessions.set(id, {
        id,
        activity: 'active',
        ...(name === undefined ? {} : { displayName: name }),
      })
      break
    }
    case 'urn:ads:event:session.activity_changed:1': {
      const session = sessions.get(id)
      if (session) sessions.set(id, { ...session, activity: event.data.activity })
      break
    }
    case 'urn:ads:event:session.ended:1':
      sessions.delete(id)
      break
    default:
      break
  }
}
