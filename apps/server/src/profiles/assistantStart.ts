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

/** What of a profile picks the config its assistant (or its pens' threads) starts on. */
export interface ConfigPick {
  readonly claude_config_ids: ReadonlyArray<string>
  readonly assistant_config_id: string | null
}

/** The config a profile's assistant starts on: its pick, if it still has it, else its first; null for none. */
export const assistantConfigOf = (p: ConfigPick): string | null =>
  p.claude_config_ids.find((c) => c === p.assistant_config_id) ?? p.claude_config_ids[0] ?? null

/**
 * Whether a change of the profile's configs moves its assistant to another agent (`agents` says each config's; one it
 * doesn't know is taken as Claude Code's): its model and effort, picked for the other agent, go then. One helper for every
 * path that changes them (`Profiles.update`, a config's deletion, settings sync).
 */
export const assistantAgentMoved = (before: ConfigPick, after: ConfigPick, agents: ReadonlyMap<string, Agent>): boolean => {
  const agent = (p: ConfigPick) => {
    const id = assistantConfigOf(p)
    return id === null ? agentOf(null) : (agents.get(id) ?? agentOf(null))
  }
  return agent(before) !== agent(after)
}

/** Which of a profile's threads start a conversation on something else now: the assistant's and its routines', the pens'. */
export interface Repick {
  readonly assistant: boolean
  readonly threads: boolean
}

type StartPicks = ConfigPick & Pick<Profile, "threads_config_id" | "assistant_model" | "assistant_effort">

/**
 * What a change of the profile changes of what its threads start with (the old `repick_threads`): the config its
 * assistant starts on, or the model or effort it picks for it; the config its pens' threads start on.
 */
export const startsChanged = (before: StartPicks, after: StartPicks): Repick => {
  const threadsOf = (p: StartPicks) => assistantConfigOf({ claude_config_ids: p.claude_config_ids, assistant_config_id: p.threads_config_id })
  return {
    assistant:
      assistantConfigOf(before) !== assistantConfigOf(after) ||
      (before.assistant_model ?? null) !== (after.assistant_model ?? null) ||
      (before.assistant_effort ?? null) !== (after.assistant_effort ?? null),
    threads: threadsOf(before) !== threadsOf(after),
  }
}
