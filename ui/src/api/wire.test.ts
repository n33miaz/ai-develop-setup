import { expect, it } from 'vitest'
import usageGet from '../../../contracts/golden/contract.local-api.server-message.v13/valid/12-usage-get.json'
import usageWithPath from '../../../contracts/golden/contract.local-api.server-message.v13/invalid/16-usage-with-config-directory.json'
import queueGet from '../../../contracts/golden/contract.local-api.server-message.v13/valid/05-queue-get.json'
import approvalList from '../../../contracts/golden/contract.local-api.server-message.v10/valid/06-approval-list.json'
import legacyQueue from '../../../contracts/golden/contract.local-api.server-message.v13/valid/07-legacy-queue.json'
import unavailableWorkdir from '../../../contracts/golden/contract.local-api.server-message.v10/valid/08-unavailable-workdir.json'
import queueAdd from '../../../contracts/golden/command.queue.add.v1/valid/01-base.json'
import queueConfigured from '../../../contracts/golden/contract.local-api.server-message.v10/valid/09-queue-configured.json'
import { newCommand } from './command'
import {
  isApprovalList,
  isHarnessList,
  isLocalCommand,
  isQueueConfigured,
  isQueueGet,
  isQueueTaskTitle,
  isResponseTo,
  isServerMessage,
  isUsageGet,
} from './wire'

it('accepts the queue and approval replies the daemon writes', () => {
  for (const reply of [queueGet, legacyQueue]) {
    expect(isServerMessage(reply)).toBe(true)
    expect(isQueueGet(reply)).toBe(true)
  }
  expect(isServerMessage(approvalList)).toBe(true)
  expect(isApprovalList(approvalList)).toBe(true)
})

it('accepts configured queue and missing work folder replies', () => {
  expect(isServerMessage(queueConfigured)).toBe(true)
  expect(isQueueConfigured(queueConfigured)).toBe(true)
  expect(isServerMessage(unavailableWorkdir)).toBe(true)
  expect(isHarnessList(unavailableWorkdir)).toBe(true)
})

it('sends a queue task only with local origin and a valid shape', () => {
  const { queue_id, title, workspace_alias, tool } = queueAdd.params
  const command = newCommand('queue.add', { queue_id, title, workspace_alias, tool })
  expect(isLocalCommand(command)).toBe(true)
  const remote = structuredClone(command)
  remote.params._meta.origin = 'remote'
  expect(isLocalCommand(remote)).toBe(false)
  expect(isLocalCommand(newCommand('queue.add', { queue_id, title, workspace_alias }))).toBe(false)
})

it.each([
  ['Conferir documentação', true],
  ['a'.repeat(120), true],
  ['a'.repeat(121), false],
  ['two  spaces', false],
  ['...', false],
  ['', false],
])('checks the task text %j against the contract', (title, valid) => {
  expect(isQueueTaskTitle(title)).toBe(valid)
})

it('accepts the usage reply and refuses a profile that carries the configuration folder', () => {
  expect(isServerMessage(usageGet)).toBe(true)
  expect(isUsageGet(usageGet)).toBe(true)
  expect(isHarnessList(usageGet)).toBe(false)
  expect(isServerMessage(usageWithPath)).toBe(false)
  expect(isUsageGet(usageWithPath)).toBe(false)
})

it('matches the organize replies only to their own methods', () => {
  const reply = (result: object) => ({ jsonrpc: '2.0', id: '01ARZ3NDEKTSV4RRFFQ69G5FAD', result })
  const plan = reply({
    version: 1,
    plan_id: '01ARZ3NDEKTSV4RRFFQ69G5FAV',
    created_at: '2026-01-01T00:00:00Z',
    root: '/srv/example',
    dry_run: true,
    moves: [],
    skipped: [],
  })
  const applied = reply({ moved: [], failed: null, not_attempted: [] })
  const acknowledged = reply({ accepted: true, replayed: false })
  const matching = (method: string) =>
    [plan, applied, acknowledged].map((value) => isResponseTo(method, value))
  expect(matching('organize.plan')).toEqual([true, false, false])
  expect(matching('organize.apply')).toEqual([false, true, false])
  expect(matching('session.write')).toEqual([false, false, true])
})
