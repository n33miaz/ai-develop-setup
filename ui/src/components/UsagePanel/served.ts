import type { CommandUsageGetResponseV1 } from '../../api/contracts'
import type { UsageBudget, UsageTool } from './UsagePanel'

/**
 * O que o núcleo serve em `usage.get`, no formato do painel. `logged_in` falso sem nenhum outro
 * metadado de status quer dizer login não observado, e o painel não afirma nada sobre ele.
 */
export function servedUsage(result: CommandUsageGetResponseV1['result']): {
  tools: readonly UsageTool[]
  budget: UsageBudget | null
} {
  return {
    tools: result.tools.map((tool) => ({
      harness: tool.harness,
      profiles: tool.profiles.map((profile) => ({
        alias: profile.account_alias,
        quota: profile.quota,
        ...(profile.logged_in || profile.auth_method || profile.provider || profile.plan_type
          ? { signedIn: profile.logged_in }
          : {}),
        ...(profile.plan_type ? { plan: profile.plan_type } : {}),
      })),
    })),
    budget: result.budget,
  }
}
