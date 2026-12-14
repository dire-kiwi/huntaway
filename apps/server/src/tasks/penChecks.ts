import { Result } from "effect"
import { Invalid, PenColor, threadKindOf } from "@huntaway/contracts"
import type { PenId, TaskPatch, ThreadKindFields } from "@huntaway/contracts"

export const PEN_COLORS: ReadonlyArray<PenColor> = PenColor.literals
export const PEN_NAME_MAX = 60

export const checkPenName = (name: string): Result.Result<string, Invalid> => {
  const n = name.trim().replace(/\s+/g, " ")
  if (n === "") return Result.fail(new Invalid({ field: "name", reason: "a pen's name must be a non-empty string" }))
  return n.length > PEN_NAME_MAX
    ? Result.fail(new Invalid({ field: "name", reason: `a pen's name can be ${PEN_NAME_MAX} characters at most` }))
    : Result.succeed(n)
}

export const nextPenColor = (used: ReadonlyArray<string>): PenColor => {
  const n = (c: string) => used.filter((u) => u === c).length
  return PEN_COLORS.reduce((best, c) => (n(c) < n(best) ? c : best), "blue")
}

export const penColorOf = (stored: string): PenColor => PEN_COLORS.find((c) => c === stored) ?? "blue"

export const reordered = <A extends { readonly id: string }>(pens: ReadonlyArray<A>, id: string, index: number): ReadonlyArray<A> => {
  const moved = pens.find((p) => p.id === id)
  if (moved === undefined) return pens
  const others = pens.filter((p) => p.id !== id)
  const at = Math.max(0, Math.min(others.length, Math.trunc(index)))
  return [...others.slice(0, at), moved, ...others.slice(at)]
}

export const canBeInPen = (task: ThreadKindFields): boolean => {
  if (task.kind !== "task") return false
  const tag = threadKindOf(task)._tag
  return tag === "Code" || tag === "Scratch" || tag === "Group" || tag === "Document"
}

export type PenWanted =
  | { readonly _tag: "Keep" }
  | { readonly _tag: "Out" }
  | { readonly _tag: "ById"; readonly id: PenId }
  | { readonly _tag: "ByName"; readonly name: string }
const refused = (field: string) => Result.fail(new Invalid({ field, reason: "only a task on the board can be in a pen" }))

export const penWanted = (task: ThreadKindFields, patch: Pick<TaskPatch, "pen" | "pen_id">): Result.Result<PenWanted, Invalid> => {
  if (patch.pen !== undefined) {
    if (patch.pen === null || patch.pen.trim() === "") return Result.succeed({ _tag: "Out" })
    if (!canBeInPen(task)) return refused("pen")
    return Result.map(checkPenName(patch.pen), (name): PenWanted => ({ _tag: "ByName", name }))
  }
  const id = patch.pen_id
  if (id === undefined) return Result.succeed({ _tag: "Keep" })
  if (id === null || id.trim() === "") return Result.succeed({ _tag: "Out" })
  return canBeInPen(task) ? Result.succeed({ _tag: "ById", id }) : refused("pen_id")
}
