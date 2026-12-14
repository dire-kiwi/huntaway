import { Effect } from "effect"
import type { Project, Task } from "@huntaway/contracts"
import { isMerged } from "../../tasks/checks.ts"

export type Lookup = (id: string) => Effect.Effect<Task | null>
const DEPTH = 16

export const taskBase = Effect.fnUntraced(function* (get: Lookup, task: Task, project: Pick<Project, "base_branch"> | null) {
  let t = task
  for (let i = 0; i < DEPTH; i++) {
    if (t.merges_into !== null) {
      const target = yield* get(t.merges_into)
      if (target !== null && isMerged(target)) {
        t = target
        continue
      }
      if (target !== null && target.status !== "done" && target.branch !== null) return target.branch
      break
    }
    if (t.start_from?.type !== "task") break
    const other = yield* get(t.start_from.task_id)
    if (other !== null && isMerged(other)) t = other
    else break
  }
  const b = t.base_branch ?? project?.base_branch ?? null
  return b !== null && b !== "" ? b : null
})

export const stackedBase = Effect.fnUntraced(function* (get: Lookup, task: Task) {
  let t = task
  for (let i = 0; i < DEPTH; i++) {
    if (t.merges_into !== null) {
      const target = yield* get(t.merges_into)
      if (target === null) return null
      if (isMerged(target)) {
        t = target
        continue
      }
      return target.status !== "done" && target.branch !== null ? target : null
    }
    if (t.start_from?.type !== "task") return null
    const other = yield* get(t.start_from.task_id)
    if (other === null) return null
    if (isMerged(other)) t = other
    else return other.branch !== null && other.branch === t.base_branch ? other : null
  }
  return null
})
