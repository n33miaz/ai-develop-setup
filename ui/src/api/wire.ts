import * as validators from 'virtual:wire-validators'
import type {
  CommandApprovalListResponseV4,
  CommandHarnessListResponseV2,
  CommandInboxGetResponseV1,
  CommandOrganizeApplyResponseV1,
  CommandOrganizePlanResponseV1,
  CommandQueueConfiguredResponseV1,
  CommandQueueGetResponseV3,
  CommandRequestV1,
  CommandUsageGetResponseV1,
  ContractLocalApiServerMessageV14,
} from './contracts'

function validate(urn: string, value: unknown): boolean {
  return validators[urn.replace(/[^a-zA-Z0-9]/g, '_')]?.(value) === true
}

export function isServerMessage(value: unknown): value is ContractLocalApiServerMessageV14 {
  if (!validate('urn:ads:contract:local-api.server-message:14', value)) return false
  const message = value as ContractLocalApiServerMessageV14
  if ('jsonrpc' in message) return true
  const event = message
  if (event.type.startsWith('urn:ads:event:session.')) {
    if (!validate(event.type, event)) return false
    const data = event.data as { session_id: string }
    if (event.stream !== `session/${data.session_id}`) return false
  }
  return true
}

export function isHarnessList(value: unknown): value is CommandHarnessListResponseV2 {
  return validate('urn:ads:command:harness.list.response:2', value)
}

export function isQueueGet(value: unknown): value is CommandQueueGetResponseV3 {
  return validate('urn:ads:command:queue.get.response:3', value)
}

export function isQueueConfigured(value: unknown): value is CommandQueueConfiguredResponseV1 {
  return validate('urn:ads:command:queue.configured.response:1', value)
}

export function isQueueTaskTitle(value: string): boolean {
  return validate('urn:ads:common:queue-task-title:1', value)
}

export function isWorkdirAlias(value: string): boolean {
  return validate('urn:ads:common:workdir-alias:1', value)
}

export function isUsageGet(value: unknown): value is CommandUsageGetResponseV1 {
  return validate('urn:ads:command:usage.get.response:1', value)
}

export function isInboxGet(value: unknown): value is CommandInboxGetResponseV1 {
  return validate('urn:ads:command:inbox.get.response:1', value)
}

export function isOrganizePlan(value: unknown): value is CommandOrganizePlanResponseV1 {
  return validate('urn:ads:command:organize.plan.response:1', value)
}

export function isOrganizeApply(value: unknown): value is CommandOrganizeApplyResponseV1 {
  return validate('urn:ads:command:organize.apply.response:1', value)
}

export function isApprovalList(value: unknown): value is CommandApprovalListResponseV4 {
  return validate('urn:ads:command:approval.list.response:4', value)
}

const RESPONSES = new Map<string, (value: unknown) => boolean>([
  ['harness.list', isHarnessList],
  ['queue.get', isQueueGet],
  ['queue.configured', isQueueConfigured],
  ['usage.get', isUsageGet],
  ['inbox.get', isInboxGet],
  ['approval.list', isApprovalList],
  ['organize.plan', isOrganizePlan],
  ['organize.apply', isOrganizeApply],
])

/**
 * Confere se a resposta, já aceita por `isServerMessage` e sem erro, é do tipo que o método pede.
 * Sem tipo próprio, só a confirmação serve.
 */
export function isResponseTo(method: string, response: { result?: object }): boolean {
  const matches = RESPONSES.get(method)
  if (matches) return matches(response)
  return response.result !== undefined && 'accepted' in response.result
}

/** Tudo o que a interface pode enviar. */
export const LOCAL_METHODS: readonly string[] = [
  'auth.hello',
  'events.subscribe',
  'harness.list',
  'queue.get',
  'queue.configured',
  'queue.add',
  'queue.create',
  'queue.start',
  'queue.stop',
  'approval.list',
  'approval.answer',
  'usage.get',
  'inbox.get',
  'session.open',
  'session.write',
  'session.resize',
  'session.close',
]

export function isLocalCommand(command: CommandRequestV1): boolean {
  return (
    LOCAL_METHODS.includes(command.method) &&
    command.params._meta.origin === 'local' &&
    validate(`urn:ads:command:${command.method}:1`, command)
  )
}
