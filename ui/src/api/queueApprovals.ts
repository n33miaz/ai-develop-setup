import type { CommandApprovalAnswerV1 } from '../../../contracts/generated/ts/command.approval.answer.v1'
import type { CommandApprovalListV1 } from '../../../contracts/generated/ts/command.approval.list.v1'
import type { CommandQueueAddV1 } from '../../../contracts/generated/ts/command.queue.add.v1'
import type { CommandQueueConfiguredV1 } from '../../../contracts/generated/ts/command.queue.configured.v1'
import type { CommandQueueCreateV1 } from '../../../contracts/generated/ts/command.queue.create.v1'
import type { CommandQueueGetV1 } from '../../../contracts/generated/ts/command.queue.get.v1'
import type { CommandQueueStartV1 } from '../../../contracts/generated/ts/command.queue.start.v1'
import type { CommandQueueStopV1 } from '../../../contracts/generated/ts/command.queue.stop.v1'
import { INTERNAL_ERROR } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import type { CoreClient } from './client'
import { newCommand } from './command'
import type { CommandRequestV1 } from './contracts'
import { isApprovalList, isLocalCommand, isQueueConfigured, isQueueGet } from './wire'

export class CommandRefusal extends Error {
  readonly code: number

  constructor(code: number) {
    super('command rejected')
    this.code = code
  }
}

type Request =
  | CommandQueueGetV1
  | CommandQueueConfiguredV1
  | CommandQueueAddV1
  | CommandQueueCreateV1
  | CommandQueueStartV1
  | CommandQueueStopV1
  | CommandApprovalListV1
  | CommandApprovalAnswerV1

type Params<Method extends Request['method']> = Omit<
  Extract<Request, { method: Method }>['params'],
  '_meta'
>

type Task = Pick<CommandQueueAddV1['params'], 'queue_id' | 'title' | 'workspace_alias' | 'tool'>

export function queueApprovals(client: Pick<CoreClient, 'send'>) {
  const unconfirmed = new Map<string, { command: CommandRequestV1; task: Task }>()

  function request<Method extends Request['method']>(method: Method, params: Params<Method>) {
    return transmit(newCommand(method, params))
  }

  async function transmit(command: CommandRequestV1) {
    const { method } = command
    const response = await client.send(command)
    if (response.id !== command.id) throw new Error('unexpected response id')
    if (response.error) throw new CommandRefusal(response.error.code)
    if (
      method !== 'queue.get' &&
      method !== 'queue.configured' &&
      method !== 'approval.list' &&
      (!response.result || !('accepted' in response.result))
    ) {
      throw new Error('invalid command acknowledgement')
    }
    return response
  }

  /** Repetir uma tarefa sem confirmação reenvia o mesmo comando, para o núcleo não criar outra. */
  async function add(task: Task) {
    const key = JSON.stringify([task.queue_id, task.title, task.workspace_alias, task.tool])
    const command = unconfirmed.get(key)?.command ?? newCommand('queue.add', task)
    if (!isLocalCommand(command)) throw new Error('invalid local command')
    try {
      const response = await transmit(command)
      unconfirmed.delete(key)
      return response
    } catch (error) {
      // An internal error may come after the core recorded the task.
      if (!(error instanceof CommandRefusal) || error.code === INTERNAL_ERROR) {
        unconfirmed.set(key, { command, task })
      }
      throw error
    }
  }

  return {
    async get(queue_id: Params<'queue.get'>['queue_id']) {
      const response = await request('queue.get', { queue_id })
      if (!isQueueGet(response) || response.result.queue_id !== queue_id) {
        throw new Error('invalid queue response')
      }
      return response.result
    },
    /** O id da fila que o núcleo serve, criada ou não. */
    async configured() {
      const response = await request('queue.configured', {})
      if (!isQueueConfigured(response)) throw new Error('invalid queue response')
      return response.result.queue_id
    },
    add,
    /** A última tarefa enviada que o núcleo ainda não confirmou. */
    unconfirmedAdd: (): Task | undefined => [...unconfirmed.values()].at(-1)?.task,
    create: (queue_id: Params<'queue.create'>['queue_id']) => request('queue.create', { queue_id }),
    start: (queue_id: Params<'queue.start'>['queue_id']) => request('queue.start', { queue_id }),
    stop: (queue_id: Params<'queue.stop'>['queue_id']) => request('queue.stop', { queue_id }),
    async list() {
      const response = await request('approval.list', {})
      if (!isApprovalList(response)) throw new Error('invalid approvals response')
      return response.result
    },
    answer: (params: Params<'approval.answer'>) => request('approval.answer', params),
  }
}
