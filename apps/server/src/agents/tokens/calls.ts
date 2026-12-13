import type { Agent } from "@huntaway/contracts"
import { isRecord, parseJson } from "../adapterSupport.ts"
import { countsFromClaude, countsFromCodex, field, sorted } from "./counts.ts"
import type { ByModel } from "./counts.ts"

export interface Spent {
  readonly runtime: Agent
  readonly models: ByModel
}

export const spentFromClaude = (result: unknown): Spent => {
  const usage = field(result, "modelUsage")
  const models: ByModel = {}
  if (isRecord(usage)) for (const [m, u] of Object.entries(usage)) models[m] = countsFromClaude(u)
  return { runtime: "claude", models: sorted(models) }
}

export const spentFromCodex = (model: string, usage: unknown): Spent => ({ runtime: "codex", models: { [model]: countsFromCodex(field(usage, "total")) } })

export const spentFromAcp = (model: string, usage: unknown): Spent => ({ runtime: "acp", models: { [model]: countsFromCodex(field(usage, "total")) } })
export const spentFromClaudeStream = (stdout: string): Spent | null => {
  const lines = stdout.split("\n")
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i] ?? ""
    if (!l.includes('"result"')) continue
    const v = parseJson(l)
    if (v !== undefined && field(v, "type") === "result") return spentFromClaude(v)
  }
  return null
}
