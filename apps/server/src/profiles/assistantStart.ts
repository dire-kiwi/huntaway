import type { Agent, Effort, Profile } from "@huntaway/contracts"

// HE-162: what a new conversation of a profile's assistant (made, or `/new`) or of one of its routines starts with. Its
// config (and with it its agent: Claude Code, Codex or an ACP agent) is the one the profile picks for its assistant
// (`assistant_config_id`); its model and effort are the profile's for the assistant when it picks them, else the ones
// the thread had, unless those were picked for another agent (a Claude alias means nothing to Codex), when it starts
// with the defaults. A thread with no config runs Claude Code (`LaunchFacts.launch`).

/** The model and effort a new conversation of the assistant or a routine starts with. */
export interface AssistantStart {
  readonly model: string | null
  readonly effort: Effort | null
}

/** The agent a config runs: Claude Code for none. */
export const agentOf = (config: { readonly agent: Agent } | null | undefined): Agent => config?.agent ?? "claude"

export const assistantStart = (input: {
  readonly profile: Pick<Profile, "assistant_model" | "assistant_effort"> | null
  /** The agent of the config it starts with. */
  readonly agent: Agent
  /** What the thread had (the assistant's own, for a routine's thread), and its config's agent; null for a new one. */
  readonly was: { readonly agent: Agent; readonly model: string | null; readonly effort: Effort | null } | null
}): AssistantStart => {
  const kept = input.was !== null && input.was.agent === input.agent ? input.was : null
  const model = input.profile?.assistant_model?.trim()
  return {
    model: model !== undefined && model !== "" ? model : (kept?.model ?? null),
    effort: input.profile?.assistant_effort ?? kept?.effort ?? null,
  }
}
