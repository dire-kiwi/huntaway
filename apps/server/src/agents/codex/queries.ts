import type { UsageLimit } from "@huntaway/contracts"
import { rfc3339 } from "../../profiles/usage/limits.ts"
import { field, strField } from "./items.ts"

export interface CodexModel {
  readonly id: string
  readonly name: string
  readonly description: string
  readonly is_default: boolean
  readonly efforts: ReadonlyArray<string>
  readonly default_effort: string | null
}

export interface CodexSkill {
  readonly name: string
  readonly description: string
}

export const parseModels = (reply: unknown): ReadonlyArray<CodexModel> => {
  const data = field(reply, "data")
  return (Array.isArray(data) ? data : []).flatMap((m: unknown): ReadonlyArray<CodexModel> => {
    if (field(m, "hidden") === true) return []
    const id = strField(m, "model") ?? strField(m, "id") ?? ""
    if (id === "") return []
    const efforts = field(m, "supportedReasoningEfforts")
    return [
      {
        id,
        name: strField(m, "displayName") ?? strField(m, "model") ?? "",
        description: strField(m, "description") ?? "",
        is_default: field(m, "isDefault") === true,
        efforts: (Array.isArray(efforts) ? efforts : []).flatMap((e: unknown) => {
          const effort = strField(e, "reasoningEffort")
          return effort === null ? [] : [effort]
        }),
        default_effort: strField(m, "defaultReasoningEffort"),
      },
    ]
  })
}

export const parseSkills = (reply: unknown): ReadonlyArray<CodexSkill> => {
  const data = field(reply, "data")
  return (Array.isArray(data) ? data : []).flatMap((entry: unknown) => {
    const skills = field(entry, "skills")
    return (Array.isArray(skills) ? skills : []).flatMap((s: unknown): ReadonlyArray<CodexSkill> => {
      if (field(s, "enabled") === false) return []
      const name = strField(s, "name")
      if (name === null) return []
      const short = strField(s, "shortDescription")
      return [{ name, description: short !== null && short !== "" ? short : (strField(s, "description") ?? "") }]
    })
  })
}

const CHEAP = /\b(?:mini|nano|lite|small|spark|fast|faster|affordable|efficient|cheap|cheaper|lightweight)\b/i
const OLD = /\b(?:older|legacy|deprecated|previous)\b/i

export const titleModel = (list: ReadonlyArray<CodexModel>): { readonly model: string | null; readonly effort: string } => {
  const text = (m: CodexModel) => `${m.id} ${m.name} ${m.description}`
  const rank = (m: CodexModel) => (OLD.test(text(m)) ? 2 : 0) + (m.is_default ? 0 : 1)
  const m = list.filter((x) => CHEAP.test(text(x))).toSorted((a, b) => rank(a) - rank(b))[0]
  return { model: m?.id ?? null, effort: m === undefined || m.efforts.length === 0 || m.efforts.includes("low") ? "low" : (m.efforts[0] ?? "low") }
}

export const rateLimits = (rl: unknown): ReadonlyArray<UsageLimit> => {
  const out: Array<UsageLimit> = []
  for (const [key, fallback] of [
    ["primary", "session"],
    ["secondary", "weekly"],
  ] as const) {
    const w = field(rl, key)
    const used = field(w, "usedPercent")
    if (typeof used !== "number") continue
    const mins = field(w, "windowDurationMins")
    const m = typeof mins === "number" && Number.isInteger(mins) ? mins : null
    const [id, label]: readonly [string, string] =
      m === null
        ? fallback === "session"
          ? ["session", "Session"]
          : ["weekly", "Weekly"]
        : m === 300
          ? ["session", "Session"]
          : m === 10080
            ? ["weekly", "Weekly"]
            : m % 1440 === 0
              ? [`window:${m}`, `${m / 1440}-day`]
              : m % 60 === 0
                ? [`window:${m}`, `${m / 60}-hour`]
                : [`window:${m}`, `${m}-minute`]
    if (out.some((l) => l.id === id)) continue
    const resets = field(w, "resetsAt")
    out.push({ id, label, percent: used, resets_at: typeof resets === "number" && Number.isInteger(resets) ? rfc3339(resets) : null })
  }
  return out
}

export const planType = (rl: unknown): string | null => strField(rl, "planType")
