import type { Agent, Effort } from "@huntaway/contracts"

export const assistantAgent = (own: ReadonlyArray<{ readonly id: string; readonly agent: Agent }>, picked: string | null | undefined): Agent | undefined =>
  (own.find((c) => c.id === picked) ?? own[0])?.agent

export interface AssistantPicks {
  readonly model: string
  readonly effort: Effort | null
  readonly agent: Agent | undefined
}

export const assistantPicksNow = (picks: AssistantPicks, now: Agent | undefined): { readonly model: string; readonly effort: Effort | null } =>
  picks.agent === now ? { model: picks.model, effort: picks.effort } : { model: "", effort: null }
