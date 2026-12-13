import type { Agent, Effort, Profile } from "@huntaway/contracts"

export interface AssistantStart {
  readonly model: string | null
  readonly effort: Effort | null
}
export const agentOf = (config: { readonly agent: Agent } | null | undefined): Agent => config?.agent ?? "claude"

export const assistantStart = (input: {
  readonly profile: Pick<Profile, "assistant_model" | "assistant_effort"> | null
  readonly agent: Agent
  readonly was: { readonly agent: Agent; readonly model: string | null; readonly effort: Effort | null } | null
}): AssistantStart => {
  const kept = input.was !== null && input.was.agent === input.agent ? input.was : null
  const model = input.profile?.assistant_model?.trim()
  return { model: model !== undefined && model !== "" ? model : (kept?.model ?? null), effort: input.profile?.assistant_effort ?? kept?.effort ?? null }
}

export interface ConfigPick {
  readonly claude_config_ids: ReadonlyArray<string>
  readonly assistant_config_id: string | null
}
export const assistantConfigOf = (p: ConfigPick): string | null =>
  p.claude_config_ids.find((c) => c === p.assistant_config_id) ?? p.claude_config_ids[0] ?? null

export const assistantAgentMoved = (before: ConfigPick, after: ConfigPick, agents: ReadonlyMap<string, Agent>): boolean => {
  const agent = (p: ConfigPick) => {
    const id = assistantConfigOf(p)
    return id === null ? agentOf(null) : (agents.get(id) ?? agentOf(null))
  }
  return agent(before) !== agent(after)
}

export interface Repick {
  readonly assistant: boolean
  readonly threads: boolean
}
type StartPicks = ConfigPick & Pick<Profile, "threads_config_id" | "assistant_model" | "assistant_effort">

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
