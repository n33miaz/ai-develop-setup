import { fireEvent, render, screen, within } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import {
  INTERNAL_ERROR,
  METHOD_NOT_FOUND,
  QUEUE_NOT_CONFIGURED,
  QUEUE_NOT_FOUND,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import { CommandRefusal } from '../api/queueApprovals'
import { createTranslator, I18nContext } from '../i18n'
import { QueuePanel } from './QueuePanel'
import { mockApi, open, toggle } from './QueueApprovals.helpers'

it('fills in the queue id the daemon reports', async () => {
  const api = mockApi()
  api.configured.mockResolvedValueOnce('local:queue.main')
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  expect(await panel.findByText('Fila configurada no daemon: local:queue.main')).toBeVisible()
  expect(panel.getByLabelText('ID da fila')).toHaveValue('local:queue.main')
})

it('asks again once when the panel reopened while a failed discovery was pending', async () => {
  const api = mockApi()
  let fail: (reason: Error) => void = () => undefined
  api.configured
    .mockReset()
    .mockReturnValueOnce(
      new Promise<string>((_, reject) => {
        fail = reject
      }),
    )
    .mockRejectedValueOnce(new Error('offline'))
    .mockResolvedValueOnce('local:queue.main')
  render(<QueuePanel api={api} />)
  const details = screen.getByText('Fila de tarefas').closest('details')
  if (!details) throw new Error('missing panel')
  await toggle(details, true)
  await toggle(details, false)
  await toggle(details, true)
  expect(api.configured).toHaveBeenCalledTimes(1)
  fail(new Error('offline'))
  await vi.waitFor(() => {
    expect(api.configured).toHaveBeenCalledTimes(2)
  })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(api.configured).toHaveBeenCalledTimes(2)
  await toggle(details, false)
  await toggle(details, true)
  expect(
    await within(details).findByText('Fila configurada no daemon: local:queue.main'),
  ).toBeVisible()
  expect(api.configured).toHaveBeenCalledTimes(3)
})

it.each([
  ['a connection failure', new Error('offline')],
  ['unavailable queue controls', new CommandRefusal(QUEUE_NOT_CONFIGURED)],
])('asks for the configured queue again after %s', async (_, error) => {
  const api = mockApi()
  api.configured.mockReset().mockRejectedValueOnce(error)
  api.configured.mockResolvedValue('local:queue.main')
  render(<QueuePanel api={api} />)
  const details = screen.getByText('Fila de tarefas').closest('details')
  if (!details) throw new Error('missing panel')
  const panel = within(details)
  await toggle(details, true)
  expect(api.configured).toHaveBeenCalledTimes(1)
  await toggle(details, false)
  expect(api.configured).toHaveBeenCalledTimes(1)
  await toggle(details, true)
  expect(await panel.findByText('Fila configurada no daemon: local:queue.main')).toBeVisible()
  expect(panel.getByLabelText('ID da fila')).toHaveValue('local:queue.main')
  expect(panel.queryByRole('alert')).toBeNull()
  await toggle(details, false)
  await toggle(details, true)
  expect(api.configured).toHaveBeenCalledTimes(2)
})

it.each([
  [
    'an internal error',
    new CommandRefusal(INTERNAL_ERROR),
    'Não foi possível descobrir a fila configurada no daemon.',
  ],
  [
    'a daemon without discovery',
    new CommandRefusal(METHOD_NOT_FOUND),
    'O daemon não informa a fila configurada.',
  ],
  [
    'a connection failure',
    new Error('offline'),
    'Não foi possível descobrir a fila configurada no daemon.',
  ],
])('shows a discovery notice after %s and clears it on success', async (_, error, notice) => {
  const api = mockApi()
  api.configured.mockReset().mockRejectedValueOnce(error).mockResolvedValue('local:queue.main')
  render(<QueuePanel api={api} />)
  const details = screen.getByText('Fila de tarefas').closest('details')
  if (!details) throw new Error('missing panel')
  const panel = within(details)
  await toggle(details, true)
  expect(await panel.findByRole('alert')).toHaveTextContent(notice)
  expect(panel.getByLabelText('ID da fila')).toHaveValue('')
  await toggle(details, false)
  await toggle(details, true)
  expect(await panel.findByText('Fila configurada no daemon: local:queue.main')).toBeVisible()
  expect(panel.getByLabelText('ID da fila')).toHaveValue('local:queue.main')
  expect(panel.queryByRole('alert')).toBeNull()
})

it.each(['pt-BR', 'en'] as const)(
  'keeps the manual lookup result visible after late discovery failure in %s',
  async (locale) => {
    const t = createTranslator(locale)
    const api = mockApi()
    let failDiscovery: (reason: Error) => void = () => undefined
    api.configured.mockReturnValueOnce(
      new Promise<string>((_, reject) => {
        failDiscovery = reject
      }),
    )
    api.get.mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_FOUND))
    render(
      <I18nContext.Provider value={t}>
        <QueuePanel api={api} />
      </I18nContext.Provider>,
    )
    const panel = await open(t('queue.heading'))
    await vi.waitFor(() => {
      expect(api.configured).toHaveBeenCalledOnce()
    })
    fireEvent.change(panel.getByLabelText(t('queue.id')), { target: { value: 'queue-1' } })
    fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
    expect(await panel.findByText(t('queue.notFound'))).toBeVisible()

    failDiscovery(new CommandRefusal(INTERNAL_ERROR))

    expect(await panel.findByText(t('queue.discoveryFailed'))).toBeVisible()
    expect(panel.getByText(t('queue.notFound'))).toBeVisible()
  },
)

it('tells a mistyped queue id apart and names the configured one', async () => {
  const api = mockApi()
  api.get.mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_FOUND))
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  await panel.findByText('Fila configurada no daemon: queue-01')
  fireEvent.change(panel.getByLabelText('ID da fila'), { target: { value: 'queue-1' } })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByRole('alert')).toHaveTextContent(
    'O daemon não serve uma fila com esse ID. A fila configurada é queue-01.',
  )
  expect(panel.queryByRole('button', { name: 'Criar fila' })).toBeNull()
})

it('tells queue controls that did not start apart from a missing queue', async () => {
  const api = mockApi()
  api.configured.mockReset().mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_CONFIGURED))
  api.get.mockRejectedValueOnce(new CommandRefusal(QUEUE_NOT_CONFIGURED))
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  expect(await panel.findByRole('alert')).toHaveTextContent('Os controles da fila não subiram')
  fireEvent.change(panel.getByLabelText('ID da fila'), { target: { value: 'queue-01' } })
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  expect(await panel.findByRole('alert')).toHaveTextContent('Os controles da fila não subiram')
  expect(panel.queryByRole('button', { name: 'Criar fila' })).toBeNull()
  expect(panel.queryByText('A fila ainda não foi criada.')).toBeNull()
})
