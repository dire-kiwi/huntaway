import { assert, describe, it } from "@effect/vitest"
import type { Task } from "@huntaway/contracts"
import { mergeFailed } from "./sets.ts"
import { task } from "./tests/rows.ts"

const m: Partial<Task> = { status: "ready_for_merge", merging: true, running: true }

describe("a set's task's merge failing", () => {
  const cases: ReadonlyArray<readonly [string, Partial<Task>, Partial<Task>, boolean]> = [
    ["its merge needs attention (a question, a failed launch)", m, { status: "needs_attention", running: false, attention_reason: "Merge conflict" }, true],
    ["moved out of the merge by the user", m, { status: "in_review", merging: false, running: false }, true],
    ["closed as not done while merging", m, { status: "done", resolution: "not_done", merging: false, running: false }, true],
    ["merged", m, { status: "done", resolution: "done", merging: false, running: false }, false],
    ["merged and handed to its project's workflow", m, { status: "ready_for_merge", merging: false, running: false }, false],
    ["stepped out to make changes (it rejoins)", m, { status: "in_progress", merging: false, remerge: true }, false],
    [
      "its summary ended, waiting for approval",
      { ...m, merge_approval: "pending" },
      { status: "needs_attention", running: false, merge_approval: "pending" },
      false,
    ],
    ["already needing attention, then moved", { ...m, status: "needs_attention", running: false }, { status: "in_review", merging: false }, false],
    ["not merging", { status: "in_review" }, { status: "needs_attention" }, false],
  ]
  it.each(cases)("%s", (_, before, after, failed) => {
    assert.strictEqual(mergeFailed(task("b", before), task("b", { ...before, ...after })), failed)
  })
})
