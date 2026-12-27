import { fireEvent, render, within } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import queued from '../../../contracts/golden/command.queue.get.response.v3/valid/01-recorded-policy.json'
import legacy from '../../../contracts/golden/command.queue.get.response.v3/valid/02-legacy-queue.json'
import running from '../../../contracts/golden/command.queue.get.response.v3/valid/03-running-session.json'
import {
  HARNESS_NOT_CONFIGURED,
  QUEUE_NOT_CREATED,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { CommandRefusal } from '../api/queueApprovals'
import { isQueueGet } from '../api/wire'
import { createTranslator, I18nContext } from '../i18n'
import { QueuePanel } from './QueuePanel'
import { type Api, mockApi, open, catalog, stopped } from './QueueApprovals.helpers'

it('creates, starts and stops a queue using the reported state', async () => {
  const api = mockApi()
  api.get
    .mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_CREATED))
    .mockResolvedValueOnce({
      queue_id: 'queue-01',
      state: 'stopped',
      policy: null,
      tasks: [],
      more_tasks: false,
    })
    .mockResolvedValueOnce({
      queue_id: 'queue-01',
      state: 'enabled',
      policy: null,
      tasks: [],
      more_tasks: false,
    })
    .mockResolvedValueOnce({
      queue_id: 'queue-01',
      state: 'stopped',
      policy: null,
      tasks: [],
      more_tasks: false,
    })
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  expect(panel.queryByRole('button', { name: 'Criar fila' })).toBeNull()
  fireEvent.change(panel.getByLabelText('ID da fila'), { target: { value: 'queue-01' } })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(panel.getByRole('status')).toHaveTextContent('Consultando')
  fireEvent.click(await panel.findByRole('button', { name: 'Criar fila' }))
  fireEvent.click(await panel.findByRole('button', { name: 'Ligar fila' }))
  fireEvent.click(await panel.findByRole('button', { name: 'Parar fila' }))
  expect(await panel.findByText('Fila parada.')).toBeVisible()
  expect(panel.getByText('A fila não tem limites registrados no histórico.')).toBeVisible()
  expect(api.create).toHaveBeenCalledWith('queue-01')
  expect(api.start).toHaveBeenCalledWith('queue-01')
  expect(api.stop).toHaveBeenCalledWith('queue-01')
})

it('offers to create a queue not created yet and refuses to start it', async () => {
  const api = mockApi()
  api.get.mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_CREATED)).mockResolvedValueOnce({
    queue_id: 'queue-01',
    state: 'stopped',
    policy: null,
    tasks: [],
    more_tasks: false,
  })
  api.start.mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_CREATED))
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  await panel.findByText('Fila configurada no daemon: queue-01')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByText('A fila ainda não foi criada.')).toBeVisible()
  expect(panel.getByRole('button', { name: 'Criar fila' })).toBeVisible()
  expect(panel.queryByRole('alert')).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  fireEvent.click(await panel.findByRole('button', { name: 'Ligar fila' }))
  expect(await panel.findByRole('alert')).toHaveTextContent(
    'A fila ainda não foi criada. Crie a fila',
  )
})

it('shows a failed query and a specific executor refusal', async () => {
  const api = mockApi()
  api.get.mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce({
    queue_id: 'queue-01',
    state: 'stopped',
    policy: null,
    tasks: [],
    more_tasks: false,
  })
  api.start.mockRejectedValueOnce(new CommandRefusal(HARNESS_NOT_CONFIGURED))
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.change(panel.getByLabelText('ID da fila'), { target: { value: 'queue-01' } })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByRole('alert')).toHaveTextContent('Não foi possível')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  fireEvent.click(await panel.findByRole('button', { name: 'Ligar fila' }))
  expect(await panel.findByRole('alert')).toHaveTextContent('executor não está configurado')
})

it('shows the limits recorded for the queue', async () => {
  const api = mockApi()
  if (!isQueueGet(queued)) throw new Error('invalid queue fixture')
  api.get.mockResolvedValueOnce(queued.result)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.change(panel.getByLabelText('ID da fila'), {
    target: { value: queued.result.queue_id },
  })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByText('Limites registrados')).toBeVisible()
  // The fixture records 2 attempts, a window of 3600 s and 60 s for the host.
  expect(panel.getByText('Tentativas por tarefa: 2')).toBeVisible()
  expect(panel.getByText('Janela de admissão: 3600 s')).toBeVisible()
  expect(panel.getByText('Prazo de confirmação da sessão pelo host: 60 s')).toBeVisible()
  expect(panel.getAllByRole('listitem')).toHaveLength(9 + queued.result.tasks.length)
  expect(panel.queryByText('A fila não tem limites registrados no histórico.')).toBeNull()
})

it('shows the running session only while the queue reports one', async () => {
  const api = mockApi()
  if (!isQueueGet(running)) throw new Error('invalid running queue fixture')
  const session = running.result.running_session_id
  if (!session) throw new Error('missing running session')
  api.get.mockResolvedValueOnce(running.result).mockResolvedValueOnce(stopped)
  render(<QueuePanel api={api} catalog={catalog} />)
  const panel = await open('Fila de tarefas')
  fireEvent.change(panel.getByLabelText('ID da fila'), {
    target: { value: running.result.queue_id },
  })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByText(`Sessão em execução: ${session}`)).toBeVisible()
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByText('Fila parada.')).toBeVisible()
  expect(panel.queryByText(/Sessão em execução/)).toBeNull()
})

it.each(['pt-BR', 'en'] as const)(
  'lists the queue tasks with their state in %s',
  async (locale) => {
    const t = createTranslator(locale)
    const api = mockApi()
    if (!isQueueGet(running) || !isQueueGet(legacy)) throw new Error('invalid queue fixture')
    const shown: Awaited<ReturnType<Api['get']>> = running.result
    const markup = '<img src=x onerror=alert(1)>'
    const [first, ...others] = shown.tasks
    if (!first) throw new Error('missing recorded task')
    api.get
      .mockResolvedValueOnce({ ...shown, tasks: [{ ...first, title: markup }, ...others] })
      .mockResolvedValueOnce(legacy.result)
      .mockResolvedValueOnce(stopped)
    render(
      <I18nContext.Provider value={t}>
        <QueuePanel api={api} />
      </I18nContext.Provider>,
    )
    const panel = await open(t('queue.heading'))
    await vi.waitFor(() => {
      expect(panel.getByLabelText(t('queue.id'))).toHaveValue('queue-01')
    })
    const refresh = () =>
      fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
    refresh()
    const list = await panel.findByRole('list', { name: t('queue.tasks') })
    const rows = within(list).getAllByRole('listitem')
    expect(rows).toHaveLength(shown.tasks.length)
    shown.tasks.forEach((task, index) => {
      expect(rows[index]).toHaveTextContent(index === 0 ? markup : (task.title ?? ''))
      expect(rows[index]).toHaveTextContent(t(`queue.task.${task.state}`))
      expect(rows[index]).toHaveTextContent(task.workspace_alias)
      expect(rows[index]).toHaveTextContent(task.tool ?? '')
    })
    expect(list.querySelector('img')).toBeNull()
    expect(panel.getAllByText(t('queue.failure.task_text_not_sent'))).toHaveLength(1)
    expect(panel.getByText(t('queue.moreTasks'))).toBeVisible()

    refresh()
    expect(await panel.findByText(t('queue.taskUntitled', { value: 'task-01' }))).toBeVisible()
    expect(panel.queryByText(t('queue.moreTasks'))).toBeNull()
    refresh()
    expect(await panel.findByText(t('queue.noTasks'))).toBeVisible()
  },
)
