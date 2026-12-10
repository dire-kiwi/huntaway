import type { Agent, Effort } from "@huntaway/contracts"

// HE-162: the profile form's assistant model and effort, which are picked for the agent the assistant starts on. However
// that agent changes (another config picked, its config unticked, the configs reordered so another is the default), the
// form shows and saves none for the new one, as the server clears them.

/** The agent the assistant starts on: its pick among the profile's configs, else the first's; undefined with none. */
export function assistantAgent(own: ReadonlyArray<{ readonly id: string; readonly agent: Agent }>, picked: string | null | undefined): Agent | undefined {
  return (own.find((c) => c.id === picked) ?? own[0])?.agent
}

/** What the form picked for the assistant, and for which agent. */
export interface AssistantPicks {
  readonly model: string
  readonly effort: Effort | null
  readonly agent: Agent | undefined
}

/** The model and effort to show and save: those picked, while the assistant starts on the agent they were picked for. */
export function assistantPicksNow(picks: AssistantPicks, now: Agent | undefined): { readonly model: string; readonly effort: Effort | null } {
  return picks.agent === now ? { model: picks.model, effort: picks.effort } : { model: "", effort: null }
}
