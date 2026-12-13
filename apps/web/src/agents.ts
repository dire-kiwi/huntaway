import { useAtomValue } from "@effect/atom-react"
import { agentOf, configModelsAtom, EFFORTS, listsModels, MODEL_ALIASES, type HostAgentConfig as ClaudeConfig } from "@huntaway/client"
import { Effort } from "@huntaway/contracts"
import { Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

export interface AgentModel {
  readonly id: string
  readonly name: string
  readonly description?: string | null
  readonly is_default: boolean
  readonly efforts: ReadonlyArray<string>
  readonly default_effort: string | null
}

export const isClaudeModel = (m: string): boolean => {
  const v = m.trim().toLowerCase()
  return MODEL_ALIASES.includes(v) || v === "default" || v === "opusplan" || v.startsWith("claude")
}

export const ownModelPick = (model: string, models: ReadonlyArray<AgentModel> | null): string =>
  isClaudeModel(model) && !(models ?? []).some((m) => m.id === model) ? "" : model

const listed = (config: ClaudeConfig | undefined): boolean => listsModels(agentOf(config))

export interface ConfigsModels {
  readonly models: Record<string, ReadonlyArray<AgentModel> | null>
  readonly loading: ReadonlyArray<ClaudeConfig>
  readonly failed: ReadonlyArray<{ readonly config: ClaudeConfig; readonly error: string }>
}

export function useConfigsModels(host: string, configs: ReadonlyArray<ClaudeConfig>): ConfigsModels {
  const asked = configs.filter(listed)
  const result = useAtomValue(
    configModelsAtom(
      host,
      asked.map((c) => c.id),
    ),
  )
  const value = AsyncResult.isSuccess(result) ? result.value : null
  return {
    models: Object.fromEntries(configs.map((c) => [c.id, listed(c) ? (value?.models[c.id] ?? null) : null])),
    loading: value === null && asked.length > 0 ? asked : [],
    failed: asked.flatMap((c) => {
      const error = value?.failed[c.id]
      return error === undefined ? [] : [{ config: c, error }]
    }),
  }
}

export function useAgentModels(host: string, config: ClaudeConfig | undefined): ReadonlyArray<AgentModel> | null {
  const all = useConfigsModels(host, config === undefined ? [] : [config])
  return config === undefined ? null : (all.models[config.id] ?? null)
}

export const modelOptions = (config: ClaudeConfig | undefined, models: ReadonlyArray<AgentModel> | null): Array<{ id: string; label: string }> =>
  listed(config)
    ? (models ?? []).map((m) => ({ id: m.id, label: m.name || m.id }))
    : MODEL_ALIASES.map((m) => ({ id: m, label: m.charAt(0).toUpperCase() + m.slice(1) }))

export function modelPlaceholder(config: ClaudeConfig | undefined): string | undefined {
  const agent = agentOf(config)
  return agent === "codex" ? "model id, e.g. gpt-6.1-sol" : agent === "acp" ? "model id, as the agent lists it" : undefined
}

const isEffort = Schema.is(Effort)

export function effortOptions(config: ClaudeConfig | undefined, models: ReadonlyArray<AgentModel> | null, model: string): Array<string> {
  if (!listed(config) || !models?.length) return [...EFFORTS]
  const m = models.find((x) => x.id === model) ?? models.find((x) => x.is_default) ?? models[0]
  return m?.efforts.length ? m.efforts.filter(isEffort) : [...EFFORTS]
}

export function inheritedModel(
  config: ClaudeConfig | undefined,
  models: ReadonlyArray<AgentModel> | null,
  ...candidates: Array<string | null | undefined>
): string | undefined {
  const own = listed(config)
  return candidates.find((m) => m?.trim() && !(own && isClaudeModel(m))) ?? (own ? models?.find((m) => m.is_default)?.id : undefined)
}
