import { describe, it } from "@effect/vitest"
import { Result } from "effect"
import { PenId, ProjectId } from "@huntaway/contracts"
import type { ThreadKindFields } from "@huntaway/contracts"
import { task as row } from "../merge/tests/rows.ts"
import { canBeInPen, checkPenName, nextPenColor, penColorOf, penWanted, reordered } from "./penChecks.ts"
import { deq, eq, isFalse, isTrue } from "./tests/helpers.ts"

const task = (fields: Partial<ThreadKindFields>): ThreadKindFields => row("t", { project_id: null, use_worktree: false, ...fields })

describe("pen rules", () => {
  it("validates names, picks colours, reorders tabs, and checks pen eligibility", () => {
    deq(checkPenName("  This   week \t"), Result.succeed("This week"))
    isTrue(Result.isFailure(checkPenName(" \n ")))
    isTrue(Result.isSuccess(checkPenName("x".repeat(60))))
    isTrue(Result.isFailure(checkPenName("x".repeat(61))))
    eq(nextPenColor([]), "blue")
    eq(nextPenColor(["blue", "blue", "orange"]), "green")
    eq(penColorOf(""), "blue")
    eq(penColorOf("teal"), "teal")
    const pens = ["a", "b", "c"].map((id) => ({ id }))
    for (const [id, index, want] of [
      ["c", 0, ["c", "a", "b"]],
      ["a", 1, ["b", "a", "c"]],
      ["a", 99, ["b", "c", "a"]],
      ["b", -3, ["b", "a", "c"]],
      ["b", 1.7, ["a", "b", "c"]],
    ] as const)
      deq(
        reordered(pens, id, index).map((p) => p.id),
        want,
      )
    const code = task({ project_id: ProjectId.make("p") })
    for (const on of [code, task({}), task({ group_name: "Shop" })]) isTrue(canBeInPen(on))
    for (const off of [
      task({ kind: "review" }),
      task({ task_type: "assistant" }),
      task({ task_type: "routine" }),
      task({ task_type: "pens" }),
      task({ task_type: "pen" }),
    ]) {
      isFalse(canBeInPen(off))
      isTrue(Result.isFailure(penWanted(off, { pen: "Today" })))
      deq(penWanted(off, { pen: " " }), Result.succeed({ _tag: "Out" }))
    }
    for (const [patch, want] of [
      [{}, { _tag: "Keep" }],
      [{ pen: null }, { _tag: "Out" }],
      [{ pen_id: null }, { _tag: "Out" }],
      [{ pen: " Today " }, { _tag: "ByName", name: "Today" }],
      [
        { pen: "Today", pen_id: PenId.make("p1") },
        { _tag: "ByName", name: "Today" },
      ],
      [{ pen_id: PenId.make("p1") }, { _tag: "ById", id: PenId.make("p1") }],
    ] as const)
      deq(penWanted(code, patch), Result.succeed(want))
  })
})
