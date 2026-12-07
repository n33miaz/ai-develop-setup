import type { RecordOrganizePlanV1 } from '../../../contracts/generated/ts/record.organize-plan.v1'
import { newCommand } from './command'
import type { CommandRequestV1 } from './contracts'
import { CommandRefusal } from './queueApprovals'

export type OrganizeSkipReason = RecordOrganizePlanV1['skipped'][number]['reason']

export interface OrganizePlannedMove {
  readonly id: string
  readonly source: string
  readonly destination: string
  readonly backup: string
  readonly category: string
  readonly reason: string
}

export interface OrganizeSkippedItem {
  readonly name: string
  readonly reason: OrganizeSkipReason
}

export interface OrganizePlan {
  readonly planId: string
  readonly createdAt: string
  readonly root: string
  readonly dryRun: true
  readonly moves: readonly OrganizePlannedMove[]
  readonly skipped: readonly OrganizeSkippedItem[]
  readonly record: RecordOrganizePlanV1
}

export interface OrganizeMovedItem {
  readonly source: string
  readonly destination: string
  readonly backup: string
}

export interface OrganizeApplyOutcome {
  readonly moved: readonly OrganizeMovedItem[]
  readonly failed: string | null
  readonly notAttempted: readonly string[]
}

export interface ApplyOrganizePlanInput {
  readonly plan: OrganizePlan
  readonly approvedIds: readonly string[]
  readonly consent: boolean
}

export interface OrganizeReply {
  readonly jsonrpc: '2.0'
  readonly id: string
  readonly result?: unknown
  readonly error?: {
    readonly code: number
    readonly message: string
    readonly data?: unknown
  }
}

export interface OrganizeTransport {
  send(command: CommandRequestV1): Promise<OrganizeReply>
}

export interface OrganizeApi {
  requestPlan(root: string): Promise<OrganizePlan>
  applyPlan(input: ApplyOrganizePlanInput): Promise<OrganizeApplyOutcome>
}

export class OrganizeRefusal extends CommandRefusal {
  readonly reason: string | undefined
  readonly outcome: OrganizeApplyOutcome | undefined

  constructor(code: number, reason?: string, outcome?: OrganizeApplyOutcome) {
    super(code)
    this.name = 'OrganizeRefusal'
    this.reason = reason
    this.outcome = outcome
  }
}

const SKIP_REASONS = new Set<string>([
  'directory',
  'symlink',
  'special',
  'hidden',
  'unsafe_name',
  'name_conflict',
])

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}

function isSkipReason(value: unknown): value is OrganizeSkipReason {
  return typeof value === 'string' && SKIP_REASONS.has(value)
}

function parsePlanRecord(value: unknown): RecordOrganizePlanV1 {
  if (
    !isObject(value) ||
    value.version !== 1 ||
    !isNonEmptyString(value.plan_id) ||
    !isNonEmptyString(value.created_at) ||
    !isNonEmptyString(value.root) ||
    value.dry_run !== true ||
    !Array.isArray(value.moves) ||
    !Array.isArray(value.skipped)
  ) {
    throw new Error('invalid organize plan response')
  }

  const seenSources = new Set<string>()
  const moves: RecordOrganizePlanV1['moves'] = []
  for (const item of value.moves) {
    if (
      !isObject(item) ||
      !isNonEmptyString(item.source) ||
      !isNonEmptyString(item.destination) ||
      !isNonEmptyString(item.backup) ||
      !isNonEmptyString(item.category) ||
      item.consent !== false ||
      seenSources.has(item.source)
    ) {
      throw new Error('invalid organize plan response')
    }
    seenSources.add(item.source)
    moves.push({
      source: item.source,
      destination: item.destination,
      backup: item.backup,
      category: item.category,
      consent: false,
    })
  }

  const skipped: RecordOrganizePlanV1['skipped'] = []
  for (const item of value.skipped) {
    if (!isObject(item) || !isNonEmptyString(item.name) || !isSkipReason(item.reason)) {
      throw new Error('invalid organize plan response')
    }
    skipped.push({
      name: item.name,
      reason: item.reason,
    })
  }

  return {
    version: 1,
    plan_id: value.plan_id,
    created_at: value.created_at,
    root: value.root,
    dry_run: true,
    moves,
    skipped,
  }
}

function parseApplyOutcome(value: unknown): OrganizeApplyOutcome | undefined {
  if (!isObject(value) || !Array.isArray(value.moved) || !Array.isArray(value.not_attempted)) {
    return undefined
  }
  if (value.failed !== null && !isNonEmptyString(value.failed)) {
    return undefined
  }

  const moved: OrganizeMovedItem[] = []
  for (const item of value.moved) {
    if (
      !isObject(item) ||
      !isNonEmptyString(item.source) ||
      !isNonEmptyString(item.destination) ||
      !isNonEmptyString(item.backup)
    ) {
      return undefined
    }
    moved.push({
      source: item.source,
      destination: item.destination,
      backup: item.backup,
    })
  }

  const notAttempted: string[] = []
  for (const name of value.not_attempted) {
    if (!isNonEmptyString(name)) return undefined
    notAttempted.push(name)
  }

  return {
    moved,
    failed: value.failed,
    notAttempted,
  }
}

function parseRefusal(error: NonNullable<OrganizeReply['error']>): OrganizeRefusal {
  const reason =
    isObject(error.data) && isNonEmptyString(error.data.reason) ? error.data.reason : undefined
  const outcome = parseApplyOutcome(error.data)
  return new OrganizeRefusal(error.code, reason, outcome)
}

export async function requestOrganizePlan(
  client: OrganizeTransport,
  root: string,
): Promise<OrganizePlan> {
  const trimmed = root.trim()
  if (trimmed.length === 0) {
    throw new Error('empty organize root')
  }

  const command = newCommand('organize.plan', { root: trimmed })
  const response = await client.send(command)
  if (response.id !== command.id) throw new Error('unexpected response id')
  if (response.error) throw parseRefusal(response.error)

  const record = parsePlanRecord(response.result)
  return {
    planId: record.plan_id,
    createdAt: record.created_at,
    root: record.root,
    dryRun: true,
    moves: record.moves.map((move) => ({
      id: move.source,
      source: move.source,
      destination: move.destination,
      backup: move.backup,
      category: move.category,
      reason: move.category,
    })),
    skipped: record.skipped.map((item) => ({
      name: item.name,
      reason: item.reason,
    })),
    record,
  }
}

export async function applyOrganizePlan(
  client: OrganizeTransport,
  input: ApplyOrganizePlanInput,
): Promise<OrganizeApplyOutcome> {
  if (!input.consent) {
    throw new Error('explicit consent required')
  }
  if (!input.plan.record.dry_run) {
    throw new Error('organize plan must come from a dry run')
  }

  const knownIds = new Set(input.plan.moves.map((move) => move.id))
  for (const id of input.approvedIds) {
    if (!knownIds.has(id)) {
      throw new Error('unknown move id')
    }
  }

  const consented = [...new Set(input.approvedIds)]
  if (consented.length === 0) {
    throw new Error('no moves approved')
  }

  const sanitizedRecord: RecordOrganizePlanV1 = {
    ...input.plan.record,
    dry_run: true,
    moves: input.plan.record.moves.map((move) => ({ ...move, consent: false })),
  }

  const command = newCommand('organize.apply', {
    root: input.plan.root,
    plan: sanitizedRecord,
    consented,
  })
  const response = await client.send(command)
  if (response.id !== command.id) throw new Error('unexpected response id')
  if (response.error) throw parseRefusal(response.error)

  const outcome = parseApplyOutcome(response.result)
  if (!outcome) throw new Error('invalid organize apply response')
  return outcome
}

export function createOrganizeApi(client: OrganizeTransport): OrganizeApi {
  return {
    requestPlan: (root) => requestOrganizePlan(client, root),
    applyPlan: (input) => applyOrganizePlan(client, input),
  }
}
