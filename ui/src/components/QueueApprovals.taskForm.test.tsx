import { act, cleanup, fireEvent, render, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it } from 'vitest'
import {
  CAPACITY_EXCEEDED,
  INTERNAL_ERROR,
  QUEUE_NOT_CONFIGURED,
  QUEUE_NOT_CREATED,
  QUEUE_NOT_FOUND,
  REMOTE_ORIGIN_REFUSED,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import type { CommandRequestV1 } from '../api'
import { CommandRefusal, queueApprovals } from '../api/queueApprovals'
import { createTranslator } from '../i18n'
import { QueuePanel } from './QueuePanel'
import { mockApi, open, stopped, openTaskForm } from './QueueApprovals.helpers'

it.each(['pt-BR', 'en'] as const)(
  'adds a task to the current queue and refreshes it in %s',
  async (locale) => {
    const { api, panel, t, fill } = await openTaskForm(locale)
    fill('  Fix the   flaky parser test ')
    const button = panel.getByRole('button', { name: t('queue.add') })
    // Both clicks land before the panel renders again.
    act(() => {
      button.click()
      button.click()
    })
    expect(await panel.findByText(t('controls.saved'))).toBeVisible()
    expect(api.add).toHaveBeenCalledExactlyOnceWith({
      queue_id: 'queue-01',
      title: 'Fix the flaky parser test',
      workspace_alias: 'repo',
      tool: 'codex',
    })
    expect(api.get).toHaveBeenCalledTimes(2)
    expect(panel.getByLabelText(t('queue.taskTitle'))).toHaveValue('')
  },
)

it('requires the text, the folder and the tool before adding a task', async () => {
  const { api, panel, t, add } = await openTaskForm()
  add()
  for (const label of ['queue.taskTitle', 'queue.taskFolder', 'queue.taskTool'] as const) {
    expect(panel.getByLabelText(t(label))).toBeInvalid()
  }
  expect(api.add).not.toHaveBeenCalled()
})

it('explains a task text the contract refuses without sending it', async () => {
  const { api, panel, t, fill, add } = await openTaskForm()
  fill('...')
  add()
  expect(await panel.findByRole('alert')).toHaveTextContent(t('queue.taskTitleInvalid'))
  expect(panel.getByLabelText(t('queue.taskTitle'))).toHaveValue('...')
  expect(api.add).not.toHaveBeenCalled()
})

it.each([
  ['a full queue', new CommandRefusal(CAPACITY_EXCEEDED), 'queue.addLimit'],
  ['a remote origin', new CommandRefusal(REMOTE_ORIGIN_REFUSED), 'controls.refused'],
  ['an internal failure', new CommandRefusal(INTERNAL_ERROR), 'controls.failed'],
  ['a lost connection', new Error('offline'), 'controls.failed'],
] as const)('keeps the queue state and the task form after %s', async (_, error, message) => {
  const { api, panel, t, fill, add } = await openTaskForm()
  api.add.mockRejectedValueOnce(error)
  fill('Fix the parser')
  add()
  expect(await panel.findByRole('alert')).toHaveTextContent(t(message))
  expect(api.get).toHaveBeenCalledTimes(1)
  expect(panel.getByText(t('queue.stopped'))).toBeVisible()
  expect(panel.getByLabelText(t('queue.taskTitle'))).toHaveValue('Fix the parser')
  add()
  expect(await panel.findByText(t('controls.saved'))).toBeVisible()
  expect(api.add).toHaveBeenCalledTimes(2)
})

it('keeps the focus and text typed while an add is pending', async () => {
  const { api, panel, t, fill } = await openTaskForm()
  let accept: (() => void) | undefined
  api.add.mockReturnValueOnce(
    new Promise((resolve) => {
      accept = () => {
        resolve({ jsonrpc: '2.0', id: 'x', result: { accepted: true, replayed: false } })
      }
    }),
  )
  fill('Fix the parser')
  const button = panel.getByRole('button', { name: t('queue.add') })
  await userEvent.click(button)
  expect(panel.getByText(t('controls.updating'))).toBeVisible()
  expect(button).toHaveFocus()
  fireEvent.change(panel.getByLabelText(t('queue.taskTitle')), { target: { value: 'Next task' } })
  accept?.()
  expect(await panel.findByText(t('controls.saved'))).toBeVisible()
  expect(button).toHaveFocus()
  expect(panel.getByLabelText(t('queue.taskTitle'))).toHaveValue('Next task')
})

it('resends a lost task with the same key after the panel is mounted again', async () => {
  const sent: CommandRequestV1[] = []
  let drop = true
  const real = queueApprovals({
    send: (command) => {
      sent.push(command)
      return drop
        ? Promise.reject(new Error('offline'))
        : Promise.resolve({
            jsonrpc: '2.0',
            id: command.id,
            result: { accepted: true, replayed: true },
          })
    },
  })
  const withRealAdd = () => {
    const api = mockApi()
    api.add.mockImplementation(real.add)
    api.unconfirmedAdd.mockImplementation(real.unconfirmedAdd)
    return api
  }
  const first = await openTaskForm('en', withRealAdd())
  const warning = first.t('queue.addUnconfirmed', { value: 'Fix the parser' })
  first.fill('Fix the parser')
  first.add()
  expect(await first.panel.findByText(warning)).toBeVisible()
  cleanup()
  drop = false
  const { panel, t, add } = await openTaskForm('en', withRealAdd())
  expect(panel.getByText(warning)).toBeVisible()
  expect(panel.getByLabelText(t('queue.taskTitle'))).toHaveValue('Fix the parser')
  add()
  expect(await panel.findByText(t('controls.saved'))).toBeVisible()
  expect(panel.queryByText(warning)).toBeNull()
  expect(sent).toHaveLength(2)
  expect(sent[1]?.params._meta.idempotency_key).toBe(sent[0]?.params._meta.idempotency_key)
})

it('limits the normalized task text by characters instead of UTF-16 units', async () => {
  const { api, panel, t, fill, add } = await openTaskForm()
  fill('')
  const input = panel.getByLabelText(t('queue.taskTitle'))
  const text = 'a' + '\u{1F600}'.repeat(60)
  await userEvent.type(input, text)
  expect(input).toHaveValue(text)
  add()
  expect(await panel.findByText(t('controls.saved'))).toBeVisible()
  expect(api.add).toHaveBeenCalledWith(expect.objectContaining({ title: text }))
  fill('a'.repeat(121))
  add()
  expect(await panel.findByRole('alert')).toHaveTextContent(t('queue.taskTitleInvalid'))
  expect(api.add).toHaveBeenCalledTimes(1)
})

it.each([
  ['a queue not created yet', QUEUE_NOT_CREATED, 'queue.missing'],
  ['an unknown queue', QUEUE_NOT_FOUND, 'queue.notFoundConfigured'],
  ['queue controls that did not start', QUEUE_NOT_CONFIGURED, 'queue.unconfigured'],
] as const)('drops the outdated state and keeps the task text after %s', async (_, code, key) => {
  const error = new CommandRefusal(code)
  const message = createTranslator('pt-BR')(key, { value: 'queue-01' })
  const { api, panel, t, fill, add } = await openTaskForm()
  api.add.mockRejectedValueOnce(error)
  fill('Fix the parser')
  add()
  expect(await panel.findByRole('alert')).toHaveTextContent(message)
  expect(api.get).toHaveBeenCalledTimes(1)
  expect(panel.queryByRole('button', { name: t('queue.add') })).toBeNull()
  expect(panel.queryByRole('button', { name: t('queue.start') })).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
  expect(await panel.findByLabelText(t('queue.taskTitle'))).toHaveValue('Fix the parser')
})

it('clears an accepted task when only the refresh fails', async () => {
  const { api, panel, t, fill, add } = await openTaskForm()
  api.get.mockRejectedValueOnce(new Error('offline'))
  fill('Fix the parser')
  add()
  expect(await panel.findByRole('alert')).toHaveTextContent(t('queue.savedRefreshFailed'))
  // What was on the screen predates the task, so none of it stays usable.
  expect(panel.queryByText(t('queue.stopped'))).toBeNull()
  expect(panel.queryByText(t('queue.noTasks'))).toBeNull()
  expect(panel.queryByRole('button', { name: t('queue.start') })).toBeNull()
  expect(panel.queryByRole('button', { name: t('queue.add') })).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
  expect(await panel.findByLabelText(t('queue.taskTitle'))).toHaveValue('')
})

it('hides the task form when the queue id changes', async () => {
  const { panel, t } = await openTaskForm()
  fireEvent.change(panel.getByLabelText(t('queue.id')), { target: { value: 'queue-02' } })
  expect(panel.queryByLabelText(t('queue.taskTitle'))).toBeNull()
})

it.each([
  ['no catalog', null],
  ['no tools', { harnesses: [], workdir_aliases: ['docs'] }],
  ['no folders', { harnesses: ['claude'], workdir_aliases: [] }],
])('explains why a task cannot be added with %s', async (_, missing) => {
  const api = mockApi()
  api.get.mockResolvedValueOnce(stopped)
  render(<QueuePanel api={api} catalog={missing} />)
  const panel = await open('Fila de tarefas')
  await panel.findByText('Fila configurada no daemon: queue-01')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByText(/precisa informar ao menos uma ferramenta/)).toBeVisible()
  expect(panel.queryByRole('button', { name: 'Adicionar tarefa' })).toBeNull()
  expect(panel.getByRole('button', { name: 'Ligar fila' })).toBeVisible()
})

it('offers only the folders a queue task accepts', async () => {
  const api = mockApi()
  api.get.mockResolvedValue(stopped)
  const mixed = { harnesses: ['claude'], workdir_aliases: ['Docs', 'team:docs', 'repo'] }
  const { rerender } = render(<QueuePanel api={api} catalog={mixed} />)
  const panel = await open('Fila de tarefas')
  await panel.findByText('Fila configurada no daemon: queue-01')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  const folder = within(await panel.findByLabelText('Pasta de trabalho'))
  expect(folder.getAllByRole('option').map((option) => option.textContent)).toEqual([
    'Escolha…',
    'repo',
  ])
  rerender(<QueuePanel api={api} catalog={{ ...mixed, workdir_aliases: ['Docs', 'team:docs'] }} />)
  expect(panel.getByText(/Nenhum apelido de pasta de trabalho serve para a fila/)).toBeVisible()
  expect(panel.queryByRole('button', { name: 'Adicionar tarefa' })).toBeNull()
})
