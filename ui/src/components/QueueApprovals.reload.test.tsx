import { fireEvent, render } from '@testing-library/react'
import { expect, it } from 'vitest'
import running from '../../../contracts/golden/command.queue.get.response.v3/valid/03-running-session.json'
import { QUEUE_NOT_CREATED } from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { CommandRefusal } from '../api/queueApprovals'
import { isQueueGet } from '../api/wire'
import { createTranslator, I18nContext } from '../i18n'
import { ApprovalsPanel } from './ApprovalsPanel'
import { QueuePanel } from './QueuePanel'
import {
  mockApi,
  open,
  reopen,
  type RecordedPage,
  recordedPage,
  pending,
  stopped,
} from './QueueApprovals.helpers'

it.each(['pt-BR', 'en'] as const)(
  'asks for the approvals again when reopened and marks the old ones in %s',
  async (locale) => {
    const t = createTranslator(locale)
    const api = mockApi()
    const first = pending<RecordedPage>()
    const second = pending<RecordedPage>()
    api.list.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    render(
      <I18nContext.Provider value={t}>
        <ApprovalsPanel api={api} />
      </I18nContext.Provider>,
    )
    const panel = await open(t('approvals.heading'))
    expect(panel.getByRole('status')).toHaveTextContent(t('controls.loading'))
    first.resolve(recordedPage())
    await panel.findByRole('article')
    expect(panel.queryByText(t('controls.updating'))).toBeNull()
    await reopen(t('approvals.heading'))
    expect(api.list).toHaveBeenCalledTimes(2)
    expect(panel.getByRole('article')).toBeVisible()
    expect(panel.getByText(t('controls.updating'))).toBeVisible()
    const approve = panel.getByRole('button', { name: t('approvals.approve') })
    const deny = panel.getByRole('button', { name: t('approvals.deny') })
    expect(approve).toHaveAttribute('aria-disabled', 'true')
    expect(deny).toHaveAttribute('aria-disabled', 'true')
    fireEvent.click(approve)
    fireEvent.click(deny)
    expect(panel.queryByRole('button', { name: t('approvals.confirmButton') })).toBeNull()
    expect(api.answer).not.toHaveBeenCalled()
    second.resolve({ approvals: [], more: false, unreadable: 0 })
    expect(await panel.findByText(t('approvals.empty'))).toBeVisible()
    expect(panel.queryByText(t('controls.updating'))).toBeNull()
  },
)

it('drops the old approvals when asking again fails', async () => {
  const api = mockApi()
  api.list.mockResolvedValueOnce(recordedPage()).mockRejectedValueOnce(new Error('offline'))
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  await panel.findByRole('article')
  await reopen('Aprovações')
  expect(await panel.findByRole('alert')).toHaveTextContent('Não foi possível')
  expect(panel.queryByRole('article')).toBeNull()
})

it('asks for the queue again when reopened with a state on the screen', async () => {
  const api = mockApi()
  const second = pending<typeof stopped>()
  api.get.mockResolvedValueOnce(stopped).mockReturnValueOnce(second.promise)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  await reopen('Fila de tarefas')
  expect(api.get).not.toHaveBeenCalled()
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  await panel.findByText('Fila parada.')
  await reopen('Fila de tarefas')
  expect(api.get).toHaveBeenCalledTimes(2)
  expect(api.get).toHaveBeenLastCalledWith('queue-01')
  expect(panel.getByText('Fila parada.')).toBeVisible()
  expect(panel.getByText(/Atualizando/)).toBeVisible()
  const start = panel.getByRole('button', { name: 'Ligar fila' })
  expect(start).toHaveAttribute('aria-disabled', 'true')
  fireEvent.click(start)
  expect(api.start).not.toHaveBeenCalled()
  second.resolve({ ...stopped, state: 'enabled' })
  expect(await panel.findByText('Fila ligada.')).toBeVisible()
  expect(panel.queryByText(/Atualizando/)).toBeNull()
})

it.each([
  ['a lost connection', new Error('offline'), 'Não foi possível concluir a consulta.'],
  ['a queue that is gone', new CommandRefusal(QUEUE_NOT_CREATED), 'A fila ainda não foi criada.'],
])('drops the old queue state after %s', async (_, error, text) => {
  const api = mockApi()
  if (!isQueueGet(running)) throw new Error('invalid running queue fixture')
  api.get.mockResolvedValueOnce(running.result).mockRejectedValueOnce(error)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  await panel.findByText(/Sessão em execução/)
  await reopen('Fila de tarefas')
  expect(await panel.findByText(text)).toBeVisible()
  expect(panel.queryByText(/Sessão em execução/)).toBeNull()
  expect(panel.queryByRole('list')).toBeNull()
})
