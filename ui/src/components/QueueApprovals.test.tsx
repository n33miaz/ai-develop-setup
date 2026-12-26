import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import recorded from '../../../contracts/golden/command.approval.list.response.v4/valid/02-with-effects.json'
import policyChanged from '../../../contracts/golden/command.approval.list.response.v4/valid/06-policy-changed.json'
import refused from '../../../contracts/golden/command.approval.list.response.v4/valid/04-refused-with-more.json'
import unreadable from '../../../contracts/golden/command.approval.list.response.v4/valid/05-empty-with-unreadable.json'
import queued from '../../../contracts/golden/command.queue.get.response.v3/valid/01-recorded-policy.json'
import legacy from '../../../contracts/golden/command.queue.get.response.v3/valid/02-legacy-queue.json'
import running from '../../../contracts/golden/command.queue.get.response.v3/valid/03-running-session.json'
import {
  CAPACITY_EXCEEDED,
  HARNESS_NOT_CONFIGURED,
  INTERNAL_ERROR,
  METHOD_NOT_FOUND,
  QUEUE_NOT_CONFIGURED,
  QUEUE_NOT_CREATED,
  QUEUE_NOT_FOUND,
  REMOTE_ORIGIN_REFUSED,
} from '../../../contracts/generated/ts/contract.local-api.error-code.v6.constants'
import type { CommandRequestV1 } from '../api'
import { CommandRefusal, queueApprovals } from '../api/queueApprovals'
import { isApprovalList, isQueueGet } from '../api/wire'
import { createTranslator, I18nContext } from '../i18n'
import { ApprovalsPanel } from './ApprovalsPanel'
import { QueuePanel } from './QueuePanel'

type Api = ReturnType<typeof queueApprovals>

function mockApi() {
  return {
    get: vi.fn<Api['get']>(),
    configured: vi.fn<Api['configured']>().mockResolvedValue('queue-01'),
    add: vi.fn<Api['add']>(),
    unconfirmedAdd: vi.fn<Api['unconfirmedAdd']>(),
    create: vi.fn<Api['create']>(),
    start: vi.fn<Api['start']>(),
    stop: vi.fn<Api['stop']>(),
    list: vi.fn<Api['list']>(),
    answer: vi.fn<Api['answer']>(),
  }
}

function toggle(details: HTMLDetailsElement, open: boolean) {
  return act(
    () =>
      new Promise<void>((resolve) => {
        details.addEventListener(
          'toggle',
          () => {
            resolve()
          },
          { once: true },
        )
        details.open = open
      }),
  )
}

async function open(name: string) {
  const details = screen.getByText(name).closest('details')
  if (!details) throw new Error('missing panel')
  await toggle(details, true)
  return within(details)
}

async function reopen(name: string) {
  const details = screen.getByText(name).closest('details')
  if (!details) throw new Error('missing panel')
  await toggle(details, false)
  await toggle(details, true)
}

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

it('shows the recorded effects and requires confirmation before answering', async () => {
  const api = mockApi()
  if (!isApprovalList(recorded)) throw new Error('invalid recorded fixture')
  const page = recorded.result
  const item = page.approvals[0]
  if (!item) throw new Error('missing recorded approval')
  api.list
    .mockResolvedValueOnce(page)
    .mockResolvedValueOnce({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  fireEvent.click(await panel.findByRole('button', { name: 'Aprovar' }))
  expect(panel.getByText('items/build.log')).toBeVisible()
  expect(api.answer).not.toHaveBeenCalled()
  fireEvent.click(panel.getByRole('button', { name: 'Cancelar' }))
  fireEvent.click(panel.getByRole('button', { name: 'Aprovar' }))
  fireEvent.click(panel.getByRole('button', { name: 'Confirmar aprovação' }))
  expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(panel.getByText('Alteração registrada.')).toBeVisible()
  expect(api.answer).toHaveBeenCalledWith({
    action_id: item.action_id,
    approval_id: item.approval_id,
    plan_hash: item.plan_hash,
    decision: 'approve',
  })
})

type RecordedPage = Awaited<ReturnType<Api['list']>>

async function openRecorded(change: (page: RecordedPage) => void = () => undefined) {
  const api = mockApi()
  const response: unknown = structuredClone(recorded)
  if (!isApprovalList(response)) throw new Error('invalid recorded fixture')
  change(response.result)
  api.list
    .mockResolvedValueOnce(response.result)
    .mockResolvedValue({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  return { api, panel, approve: await panel.findByRole('button', { name: 'Aprovar' }) }
}

// A browser clicks the focused button on every Enter keydown that is not prevented.
function pressEnter(repeat: boolean) {
  const target = document.activeElement
  if (!target) throw new Error('nothing focused')
  if (fireEvent.keyDown(target, { key: 'Enter', repeat })) fireEvent.click(target, { detail: 0 })
}

it('does not approve on a double click', async () => {
  const { api, panel, approve } = await openRecorded()
  await userEvent.dblClick(approve)
  expect(api.answer).not.toHaveBeenCalled()
  expect(panel.getByRole('button', { name: 'Confirmar aprovação' })).toBeVisible()
})

it('ignores the second click of a double click on every confirmation button', async () => {
  const { api, panel, approve } = await openRecorded()
  fireEvent.click(approve, { detail: 1 })
  for (const name of ['Cancelar', 'Confirmar aprovação']) {
    fireEvent.click(panel.getByRole('button', { name }), { detail: 2 })
    expect(panel.getByRole('button', { name: 'Confirmar aprovação' })).toBeVisible()
  }
  expect(api.answer).not.toHaveBeenCalled()
})

it('does not approve while Enter is held down', async () => {
  const { api, panel, approve } = await openRecorded()
  approve.focus()
  pressEnter(false)
  for (let press = 0; press < 5; press += 1) pressEnter(true)
  expect(api.answer).not.toHaveBeenCalled()
  const confirm = panel.getByRole('button', { name: 'Confirmar aprovação' })
  confirm.focus()
  pressEnter(true)
  expect(api.answer).not.toHaveBeenCalled()
})

it('approves once after one click on each step', async () => {
  const { api, panel, approve } = await openRecorded()
  await userEvent.click(approve)
  await userEvent.click(panel.getByRole('button', { name: 'Confirmar aprovação' }))
  expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(api.answer).toHaveBeenCalledTimes(1)
})

it('puts a focused Cancel in the place of Approve and returns the focus', async () => {
  const { panel, approve } = await openRecorded()
  const place = Array.from(approve.parentElement?.children ?? []).indexOf(approve)
  await userEvent.click(approve)
  const cancel = panel.getByRole('button', { name: 'Cancelar' })
  expect(cancel).not.toBe(approve)
  expect(cancel).toHaveFocus()
  expect(Array.from(cancel.parentElement?.children ?? []).indexOf(cancel)).toBe(place)
  await userEvent.click(cancel)
  expect(panel.getByRole('button', { name: 'Aprovar' })).toHaveFocus()
})

it.each([['Confirmar aprovação'], ['Negar'], ['Consultar']])(
  'keeps the focus in the panel when "%s" reloads the list',
  async (name) => {
    const { api, panel, approve } = await openRecorded()
    if (name === 'Confirmar aprovação') await userEvent.click(approve)
    await userEvent.click(panel.getByRole('button', { name }))
    expect(await panel.findByText('Nenhuma aprovação pendente.')).toBeVisible()
    expect(api.list).toHaveBeenCalledTimes(2)
    expect(panel.getByRole('button', { name: 'Consultar' })).toHaveFocus()
  },
)

it('isolates file names and shows invisible direction characters as codes', async () => {
  const { panel } = await openRecorded((page) => {
    const target = page.approvals[0]?.plan.targets[0]
    if (!target) throw new Error('missing recorded target')
    target.path = 'items/report\u202Egpj.exe\u2069'
  })
  const name = panel.getByText('items/report[U+202E]gpj.exe[U+2069]')
  expect(name.tagName).toBe('BDI')
  expect(panel.getByText('items/build.log').tagName).toBe('BDI')
})

it('marks omitted and unapprovable items while allowing denial', async () => {
  const api = mockApi()
  if (!isApprovalList(refused)) throw new Error('invalid refused fixture')
  api.list.mockResolvedValueOnce(refused.result)
  api.answer.mockRejectedValueOnce(new CommandRefusal(123))
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  expect(await panel.findByText(/Há mais itens pendentes/)).toBeVisible()
  expect(panel.getByText('O ensaio foi recusado.')).toBeVisible()
  expect(panel.getByRole('button', { name: 'Aprovar' })).toBeDisabled()
  fireEvent.click(panel.getByRole('button', { name: 'Negar' }))
  expect(await panel.findByRole('alert')).toHaveTextContent('O núcleo recusou')
  expect(api.answer).toHaveBeenCalledWith(expect.objectContaining({ decision: 'deny' }))
})

it.each([
  ['pt-BR', 'A política atual impede a aprovação deste pedido.'],
  ['en', 'The current policy prevents approval of this request.'],
] as const)('explains a policy change and allows denial in %s', async (locale, message) => {
  const t = createTranslator(locale)
  const api = mockApi()
  if (!isApprovalList(policyChanged)) throw new Error('invalid policy change fixture')
  const item = policyChanged.result.approvals[0]
  if (!item) throw new Error('missing approval with changed policy')
  api.list
    .mockResolvedValueOnce(policyChanged.result)
    .mockResolvedValueOnce({ approvals: [], more: false, unreadable: 0 })
  render(
    <I18nContext.Provider value={t}>
      <ApprovalsPanel api={api} />
    </I18nContext.Provider>,
  )
  const panel = await open(t('approvals.heading'))
  expect(await panel.findByText(message)).toBeVisible()
  expect(panel.getByRole('button', { name: t('approvals.approve') })).toBeDisabled()
  fireEvent.click(panel.getByRole('button', { name: t('approvals.deny') }))
  expect(await panel.findByText(t('approvals.empty'))).toBeVisible()
  expect(api.answer).toHaveBeenCalledWith({
    action_id: item.action_id,
    approval_id: item.approval_id,
    plan_hash: item.plan_hash,
    decision: 'deny',
  })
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

const catalog = { harnesses: ['claude', 'codex'], workdir_aliases: ['docs', 'repo'] }
const stopped: Awaited<ReturnType<Api['get']>> = {
  queue_id: 'queue-01',
  state: 'stopped',
  policy: null,
  tasks: [],
  more_tasks: false,
}

async function openTaskForm(locale: 'pt-BR' | 'en' = 'pt-BR', api = mockApi()) {
  const t = createTranslator(locale)
  api.get.mockResolvedValue(stopped)
  render(
    <I18nContext.Provider value={t}>
      <QueuePanel api={api} catalog={catalog} />
    </I18nContext.Provider>,
  )
  const panel = await open(t('queue.heading'))
  await panel.findByText(t('queue.configured', { value: 'queue-01' }))
  expect(panel.queryByLabelText(t('queue.taskTitle'))).toBeNull()
  fireEvent.click(panel.getByRole('button', { name: t('controls.refresh') }))
  await panel.findByLabelText(t('queue.taskTitle'))
  const fill = (title: string) => {
    fireEvent.change(panel.getByLabelText(t('queue.taskTitle')), { target: { value: title } })
    fireEvent.change(panel.getByLabelText(t('queue.taskFolder')), { target: { value: 'repo' } })
    fireEvent.change(panel.getByLabelText(t('queue.taskTool')), { target: { value: 'codex' } })
  }
  const add = () => {
    fireEvent.click(panel.getByRole('button', { name: t('queue.add') }))
  }
  return { api, panel, t, fill, add }
}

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

it('tells the owner how many unreadable requests were left out', async () => {
  const api = mockApi()
  if (!isApprovalList(unreadable)) throw new Error('invalid unreadable fixture')
  api.list.mockResolvedValueOnce(unreadable.result)
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  expect(await panel.findByText(/Pedidos com histórico ilegível fora da lista: 2\./)).toBeVisible()
  expect(panel.queryByText('Nenhuma aprovação pendente.')).toBeNull()
})

function pending<Value>() {
  let resolve: (value: Value) => void = () => undefined
  let reject: (reason: Error) => void = () => undefined
  const promise = new Promise<Value>((accept, refuse) => {
    resolve = accept
    reject = refuse
  })
  return { promise, resolve, reject }
}

function recordedPage(): RecordedPage {
  const response: unknown = structuredClone(recorded)
  if (!isApprovalList(response)) throw new Error('invalid recorded fixture')
  return response.result
}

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

it.each([
  ['create', 'Criar fila', new CommandRefusal(QUEUE_NOT_CREATED)],
  ['start', 'Ligar fila', 'stopped'],
  ['stop', 'Parar fila', 'enabled'],
] as const)('keeps the keyboard focus in the queue after %s', async (action, name, before) => {
  const user = userEvent.setup()
  const api = mockApi()
  const query = pending<typeof stopped>()
  api.get.mockReturnValueOnce(query.promise)
  const answer = pending<typeof stopped>()
  api.get.mockReturnValueOnce(answer.promise)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  const id = panel.getByLabelText('ID da fila')
  id.focus()
  await user.keyboard('{Enter}')
  expect(panel.getByText('Consultando o núcleo…')).toBeVisible()
  expect(id).toHaveFocus()
  expect(id).toHaveAttribute('aria-disabled', 'true')
  await user.keyboard('x')
  expect(id).toHaveValue('queue-01')
  if (typeof before === 'string') query.resolve({ ...stopped, state: before })
  else query.reject(before)
  const button = await panel.findByRole('button', { name })
  expect(id).toHaveFocus()
  await user.tab()
  const refresh = panel.getByRole('button', { name: 'Consultar' })
  expect(refresh).toHaveFocus()
  await user.tab()
  expect(button).toHaveFocus()
  await user.keyboard('{Enter}')
  expect(api[action]).toHaveBeenCalledExactlyOnceWith('queue-01')
  expect(button).not.toBeInTheDocument()
  expect(refresh).toHaveFocus()
  expect(refresh).toHaveAttribute('aria-disabled', 'true')
  await user.keyboard('{Enter}')
  expect(api.get).toHaveBeenCalledTimes(2)
  answer.resolve(stopped)
  expect(await panel.findByText('Alteração registrada.')).toBeVisible()
  expect(refresh).toHaveFocus()
  expect(refresh).not.toHaveAttribute('aria-disabled', 'true')
})

it('moves the focus to Refresh when a new answer removes the focused button', async () => {
  const api = mockApi()
  const second = pending<typeof stopped>()
  api.get.mockResolvedValueOnce(stopped).mockReturnValueOnce(second.promise)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  await panel.findByText('Fila parada.')
  await reopen('Fila de tarefas')
  panel.getByRole('button', { name: 'Ligar fila' }).focus()
  second.resolve({ ...stopped, state: 'enabled' })
  expect(await panel.findByRole('button', { name: 'Parar fila' })).not.toHaveFocus()
  expect(panel.getByRole('button', { name: 'Consultar' })).toHaveFocus()
})

it('leaves the focus outside the panel alone when an answer arrives', async () => {
  const api = mockApi()
  const first = pending<RecordedPage>()
  api.list.mockReturnValueOnce(first.promise)
  render(
    <>
      <button>outside</button>
      <ApprovalsPanel api={api} />
    </>,
  )
  const panel = await open('Aprovações')
  screen.getByRole('button', { name: 'outside' }).focus()
  first.resolve(recordedPage())
  await panel.findByRole('article')
  expect(screen.getByRole('button', { name: 'outside' })).toHaveFocus()
})

it('says which approval each button acts on and announces the confirmation', async () => {
  const api = mockApi()
  const page = recordedPage()
  const [item] = page.approvals
  if (!item) throw new Error('missing recorded approval')
  const summaries = ['Delete the build log', 'Move the old report']
  page.approvals = summaries.map((summary, index) => ({
    ...item,
    summary,
    approval_id: `${item.approval_id.slice(0, -1)}${String(index)}`,
  }))
  api.list.mockResolvedValueOnce(page)
  render(<ApprovalsPanel api={api} />)
  const panel = await open('Aprovações')
  await panel.findAllByRole('article')
  const confirmation = 'Confira os efeitos registrados abaixo antes de confirmar.'
  for (const summary of summaries) {
    const article = within(panel.getByRole('article', { name: summary }))
    for (const name of ['Aprovar', 'Negar']) {
      expect(article.getByRole('button', { name })).toHaveAccessibleDescription(summary)
    }
    // The live region is already there, empty, so filling it is announced.
    const status = article.getByRole('status')
    expect(status).toBeEmptyDOMElement()
    await userEvent.click(article.getByRole('button', { name: 'Aprovar' }))
    expect(article.getByRole('status')).toBe(status)
    expect(status).toHaveTextContent(confirmation)
    for (const name of ['Cancelar', 'Confirmar aprovação']) {
      expect(article.getByRole('button', { name })).toHaveAccessibleDescription(
        `${summary} ${confirmation}`,
      )
    }
    await userEvent.click(article.getByRole('button', { name: 'Cancelar' }))
    expect(status).toBeEmptyDOMElement()
  }
})

it('ignores the second click of a double click and a held Enter on a queue button', async () => {
  const api = mockApi()
  api.get.mockResolvedValue(stopped)
  render(<QueuePanel api={api} />)
  const panel = await open('Fila de tarefas')
  fireEvent.click(panel.getByRole('button', { name: 'Consultar' }))
  const start = await panel.findByRole('button', { name: 'Ligar fila' })
  fireEvent.click(start, { detail: 2 })
  start.focus()
  pressEnter(true)
  expect(api.start).not.toHaveBeenCalled()
  // Holding a key still repeats it in a text field.
  expect(fireEvent.keyDown(panel.getByLabelText('ID da fila'), { key: ' ', repeat: true })).toBe(
    true,
  )
  pressEnter(false)
  expect(api.start).toHaveBeenCalledOnce()
})

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)))

it('does not send a form again on the second click of a double click', async () => {
  const { api, panel, t, fill } = await openTaskForm()
  const refresh = panel.getByRole('button', { name: t('controls.refresh') })
  fireEvent.click(refresh, { detail: 1 })
  await vi.waitFor(() => {
    expect(refresh).toHaveAttribute('aria-disabled', 'false')
  })
  expect(api.get).toHaveBeenCalledTimes(2)
  fireEvent.click(refresh, { detail: 2 })
  await settle()
  expect(api.get).toHaveBeenCalledTimes(2)
  // The refused task stays filled in, so a second submit would be valid.
  api.add.mockRejectedValue(new CommandRefusal(CAPACITY_EXCEEDED))
  fill('Fix the parser')
  const add = panel.getByRole('button', { name: t('queue.add') })
  fireEvent.click(add, { detail: 1 })
  await panel.findByRole('alert')
  fireEvent.click(add, { detail: 2 })
  await settle()
  expect(api.add).toHaveBeenCalledOnce()
})

it('sends one request while Enter is held in a field', async () => {
  const user = userEvent.setup()
  const { api, panel, t, fill } = await openTaskForm()
  api.add.mockRejectedValue(new CommandRefusal(CAPACITY_EXCEEDED))
  fill('Fix the parser')
  panel.getByLabelText(t('queue.taskTitle')).focus()
  await user.keyboard('{Enter>4/}')
  expect(await panel.findByRole('alert')).toBeVisible()
  expect(api.add).toHaveBeenCalledOnce()
  panel.getByLabelText(t('queue.id')).focus()
  await user.keyboard('{Enter>4/}')
  expect(api.get).toHaveBeenCalledTimes(2)
  await user.keyboard('{x>3/}')
  expect(panel.getByLabelText(t('queue.id'))).toHaveValue('queue-01xxx')
})

it('opens a panel once while Enter is held on its heading', async () => {
  const user = userEvent.setup()
  const api = mockApi()
  api.list.mockResolvedValue({ approvals: [], more: false, unreadable: 0 })
  render(<ApprovalsPanel api={api} />)
  await user.tab()
  await user.keyboard('{Enter>4/}')
  expect(await screen.findByText('Nenhuma aprovação pendente.')).toBeVisible()
  expect(api.list).toHaveBeenCalledOnce()
})

it('keeps the focus in the field while the window is in the background', async () => {
  const { api, panel, t } = await openTaskForm()
  const id = panel.getByLabelText(t('queue.id'))
  id.focus()
  // In a background window the element stays active but does not match :focus.
  const content = id.closest('details')?.lastElementChild
  if (!content) throw new Error('missing content')
  const query = content.querySelector.bind(content)
  vi.spyOn(content, 'querySelector').mockImplementation((selector: string) =>
    selector.includes(':focus') ? null : query(selector),
  )
  const answer = pending<typeof stopped>()
  api.get.mockReturnValueOnce(answer.promise)
  await userEvent.keyboard('{Enter}')
  expect(panel.getByText(t('controls.updating'))).toBeVisible()
  expect(id).toHaveFocus()
  answer.resolve(stopped)
  await vi.waitFor(() => {
    expect(panel.queryByText(t('controls.updating'))).toBeNull()
  })
  expect(id).toHaveFocus()
})
