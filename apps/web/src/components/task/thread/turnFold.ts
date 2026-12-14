import { QUESTION_TOOLS } from "@huntaway/client"
import type { Item, ResultData } from "./threadModel"

export interface FoldedTurn {
  readonly at: string
  readonly folded: ReadonlySet<string>
  readonly calls: ReadonlyArray<string>
  readonly result: ResultData | null
  readonly waited: boolean
  readonly failed: boolean
}

const isToolPrompt = (it: Extract<Item, { type: "permission" }>) =>
  it.data.kind === undefined && it.data.tool_name !== "ExitPlanMode" && !QUESTION_TOOLS.includes(it.data.tool_name)

export function finishedTurns(items: ReadonlyArray<Item>, learning = false): Array<FoldedTurn> {
  const out: Array<FoldedTurn> = []
  let folded = new Set<string>()
  let calls: Array<string> = []
  let at: string | null = null
  let waited = false
  let failed = false
  const reset = () => {
    folded = new Set()
    calls = []
    at = null
    waited = false
    failed = false
  }
  for (const it of items) {
    if (it.type === "user") {
      if (!it.steered) reset()
    } else if (it.type === "tools") {
      at ??= it.key
      folded.add(it.key)
      for (const c of it.calls) {
        calls.push(c.id)
        if (c.result?.isError) failed = true
      }
    } else if (it.type === "thinking" && learning) {
      at ??= it.key
      folded.add(it.key)
    } else if (it.type === "permission" && isToolPrompt(it)) {
      waited = true
      if (it.data.status === "denied") failed = true
      if (it.data.status !== "pending") folded.add(it.key)
    } else if (it.type === "result") {
      if (at !== null) {
        folded.add(it.key)
        out.push({ at, folded, calls, result: it.data, waited, failed })
      }
      reset()
    } else if (it.type === "compact" && it.result) reset()
  }
  if (learning && at !== null) out.push({ at, folded, calls, result: null, waited, failed })
  return out
}

const MAX_WORK_MS = 12 * 60 * 60 * 1000
export const workedMs = (result: ResultData): number | null =>
  result.duration_ms != null && result.duration_ms >= 1000 && result.duration_ms < MAX_WORK_MS ? result.duration_ms : null
