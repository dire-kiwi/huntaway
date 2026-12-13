import { isRecord } from "../adapterSupport.ts"
import { isClaudeModel } from "../codex/spec.ts"
import { configOptions, selectValues } from "./protocol.ts"
import type { ConfigOption, SessionResponse } from "./protocol.ts"

export type Choice =
  | { readonly _tag: "Config"; readonly configId: string; readonly value: string }
  | { readonly _tag: "SetModel"; readonly modelId: string }
  | { readonly _tag: "SetMode"; readonly modeId: string }
  | { readonly _tag: "Unavailable"; readonly what: string }
  | { readonly _tag: "None" }

const none: Choice = { _tag: "None" }
const selects = (session: SessionResponse): ReadonlyArray<ConfigOption> =>
  configOptions(session.configOptions).filter((o) => o.type === undefined || o.type === null || o.type === "select")
const offers = (option: ConfigOption, value: string) => selectValues(option).some((v) => v.value === value)

export const modelOption = (session: SessionResponse): ConfigOption | undefined => {
  const all = selects(session)
  return all.find((o) => o.id === "model") ?? all.find((o) => o.category === "model")
}
export const effortOption = (session: SessionResponse): ConfigOption | undefined => selects(session).find((o) => o.category === "thought_level")
const modeOption = (session: SessionResponse): ConfigOption | undefined => selects(session).find((o) => o.category === "mode")
const current = (option: ConfigOption | undefined): string | null => (typeof option?.currentValue === "string" ? option.currentValue : null)
const isCodexModel = (model: string): boolean => /^(gpt-|codex|o\d)/iu.test(model.trim())

export const modelChoice = (session: SessionResponse, wanted: string | null): Choice => {
  if (wanted === null || wanted === "") return none
  const missing: Choice = isClaudeModel(wanted) || isCodexModel(wanted) ? none : { _tag: "Unavailable", what: `the model ${wanted}` }
  const option = modelOption(session)
  if (option !== undefined) return current(option) === wanted ? none : offers(option, wanted) ? { _tag: "Config", configId: option.id, value: wanted } : missing
  const legacy = session.models
  if (legacy?.currentModelId === wanted) return none
  return (legacy?.availableModels ?? []).some((m) => m.modelId === wanted) ? { _tag: "SetModel", modelId: wanted } : missing
}

export const effortChoice = (session: SessionResponse, wanted: string | null): Choice => {
  if (wanted === null || wanted === "") return none
  const option = effortOption(session)
  if (option === undefined || current(option) === wanted) return none
  return offers(option, wanted) ? { _tag: "Config", configId: option.id, value: wanted } : { _tag: "Unavailable", what: `the effort ${wanted}` }
}

const MODE_CANDIDATES: Readonly<Record<string, ReadonlyArray<string>>> = {
  bypassPermissions: ["yolo", "bypassPermissions", "full-access", "full_access"],
  auto: ["auto", "default"],
  acceptEdits: ["auto_edit", "acceptEdits", "accept-edits", "default"],
  plan: ["plan", "default"],
}

export const modeCandidates = (mode: string): ReadonlyArray<string> => MODE_CANDIDATES[mode] ?? ["default"]
export const fullAccess = (mode: string): boolean => mode === "bypassPermissions"
export const currentMode = (session: SessionResponse): string | null => current(modeOption(session)) ?? session.modes?.currentModeId ?? null
export const asksNothing = (id: string | null): boolean => id !== null && modeCandidates("bypassPermissions").includes(id)
export const reportsModes = (session: SessionResponse): boolean => modeOption(session) !== undefined || (session.modes?.availableModes ?? []).length > 0

export const modeChoice = (session: SessionResponse, mode: string): Choice => {
  const option = modeOption(session)
  const wanted = modeCandidates(mode)
  const unavailable: Choice = { _tag: "Unavailable", what: `a mode for the board's ${mode}` }
  if (option !== undefined) {
    const id = wanted.find((w) => offers(option, w))
    return id === undefined ? unavailable : current(option) === id ? none : { _tag: "Config", configId: option.id, value: id }
  }
  const available = session.modes?.availableModes ?? []
  if (available.length === 0) return none
  const id = wanted.find((w) => available.some((m) => m.id === w))
  return id === undefined ? unavailable : session.modes?.currentModeId === id ? none : { _tag: "SetMode", modeId: id }
}

export const currentModel = (session: SessionResponse): string | null => current(modelOption(session)) ?? session.models?.currentModelId ?? null
export const withConfigOptions = (session: SessionResponse, options: unknown): SessionResponse =>
  Array.isArray(options) ? { ...session, configOptions: options } : session
export const withValue = (session: SessionResponse, configId: string, value: string): SessionResponse => ({
  ...session,
  configOptions: (session.configOptions ?? []).map((o) => (isRecord(o) && o["id"] === configId ? Object.assign({}, o, { currentValue: value }) : o)),
})
export const withModel = (session: SessionResponse, modelId: string): SessionResponse =>
  session.models === undefined || session.models === null ? session : { ...session, models: { ...session.models, currentModelId: modelId } }

export interface ModelList {
  readonly models: ReadonlyArray<{ readonly id: string; readonly name: string; readonly description: string | null }>
  readonly current: string | null
  readonly efforts: ReadonlyArray<string>
  readonly default_effort: string | null
}

export const modelList = (session: SessionResponse): ModelList => {
  const option = modelOption(session)
  const models =
    option !== undefined
      ? selectValues(option).map((v) => ({ id: v.value, name: v.name ?? v.value, description: v.description ?? null }))
      : (session.models?.availableModels ?? []).map((m) => ({ id: m.modelId, name: m.name ?? m.modelId, description: m.description ?? null }))
  const effort = effortOption(session)
  return {
    models,
    current: currentModel(session),
    efforts: effort === undefined ? [] : selectValues(effort).map((v) => v.value),
    default_effort: current(effort),
  }
}

/** Words in a model's id, name or description that mark a cheap/fast model, the lightest tier, or a superseded one. */
const CHEAP = /\b(?:flash|haiku|mini|nano|lite|small|spark|fast|faster|affordable|efficient|cheap|cheaper|lightweight)\b/i
const LITE = /\b(?:lite|nano)\b/i
const OLD = /\b(?:older|legacy|deprecated|previous)\b/i
const LOWEST_EFFORTS = ["none", "minimal", "low"] as const

const modelText = (m: ModelList["models"][number]) => `${m.id} ${m.name} ${m.description ?? ""}`.replaceAll("_", " ")

/**
 * The cheapest model a session offers (for titles, HE-168): lightest current cheap model first, current before the
 * rest within a tier, else null (keep the session's own model).
 */
export const cheapModel = (session: SessionResponse): string | null => {
  const list = modelList(session)
  const rank = (m: ModelList["models"][number]) => {
    const t = modelText(m)
    return (OLD.test(t) ? 4 : 0) + (LITE.test(t) ? 0 : 2) + (m.id === list.current ? 0 : 1)
  }
  const cheap = list.models.filter((m) => CHEAP.test(modelText(m))).toSorted((a, b) => rank(a) - rank(b))
  return cheap[0]?.id ?? null
}

/** The lowest effort a session's `thought_level` option offers (for titles, HE-168), or null if it has none. */
export const lowestEffort = (session: SessionResponse): string | null => {
  const { efforts } = modelList(session)
  if (efforts.length === 0) return null
  return LOWEST_EFFORTS.find((e) => efforts.includes(e)) ?? efforts[0] ?? null
}
