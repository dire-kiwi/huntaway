import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import { ProjectId, TaskId } from "@huntaway/contracts"
import type { NewTask, Task } from "@huntaway/contracts"
import { task } from "../merge/tests/rows.ts"
import { checkSet, freeBranchName, handOnSet, setBranchBase, setOf, setPenName, setWaitsFor } from "./sets.ts"
import { deq, eq } from "./tests/helpers.ts"

const BASE = "ia/he-7-api-and-client"
const follower = (id: string, over: Partial<Task> = {}) => task(id, { lead_id: TaskId.make("a"), ...over })
const lead = (over: Partial<Task> = {}) => task("a", over)
const write = (rows: ReturnType<typeof handOnSet>) => rows.map((r) => `${r.id}→${r.lead_id ?? "null"}`)
const refusal = (input: NewTask, others: ReadonlyArray<string> = ["API"]) => {
  const r = checkSet(input, others)
  return Result.isFailure(r) ? `${r.failure.field}: ${r.failure.reason}` : "ok"
}
const ids = (xs: ReadonlyArray<Task>) => xs.map((t) => t.id)

describe("a set's branch name and pen", () => {
  const cases: ReadonlyArray<readonly [string, ReadonlyArray<string>, string | null]> = [
    ["nothing taken", [], BASE],
    ["other branches only", ["main", "ia/he-6-other", "ia/he-70-api-and-client"], BASE],
    ["taken", [BASE], `${BASE}-2`],
    ["taken with -2", [BASE, `${BASE}-2`], `${BASE}-3`],
    ["a folder of it taken", [`${BASE}/x`], `${BASE}-2`],
    ["a branch it would be a folder of", ["ia/he-7-api-and-client-2/deep"], BASE],
    ["one it would sit in", ["ia"], null],
    ["one that only starts the same", [`${BASE}x`, `${BASE}-2x`], BASE],
    ["taken, and -2 nests with another", [BASE, `${BASE}-2/y`], `${BASE}-3`],
    ["taken up to -49", [BASE, ...Array.from({ length: 48 }, (_, i) => `${BASE}-${i + 2}`)], `${BASE}-50`],
    ["taken up to -50", [BASE, ...Array.from({ length: 49 }, (_, i) => `${BASE}-${i + 2}`)], null],
  ]
  it.each(cases)("with %s", (_what, taken, expected) => eq(freeBranchName(BASE, taken), expected))

  it("derives branch base and pen name from title", () => {
    eq(setBranchBase("HE-7", "API and client!"), BASE)
    eq(setBranchBase("HE-7", "!!!"), "ia/he-7")
    eq(setBranchBase("WEB-12", "x".repeat(60)), `ia/web-12-${"x".repeat(40)}`)
    eq(setPenName("  API   and client "), "API and client")
    eq(setPenName(`${"word ".repeat(12)}end`), "word ".repeat(12).trim())
  })
})

describe("what can be a set", () => {
  const project = ProjectId.make("p")
  const ok = { project_id: project, title: "API and client" }
  const S = "a set of tasks across repositories"
  const F = "each of its worktrees starts from its own project's base branch"
  const cases: ReadonlyArray<readonly [string, NewTask, string]> = [
    ["in project", ok, "ok"],
    ["base branch", { ...ok, start_from: "", merges_into: " " }, "ok"],
    ["scratch", { ...ok, task_type: "scratch" }, `also_in: a scratch task can't be ${S}: it has no worktree or branch`],
    [
      "group",
      { profile_id: undefined, group: "Shop", title: "Plan" },
      `also_in: a group task can't be ${S}: it plans across the group's projects, with no worktree`,
    ],
    ["no project", { title: "Notes" }, `also_in: ${S} starts in a project: give project_id`],
    ["no worktree", { ...ok, use_worktree: false }, `also_in: ${S} works in a worktree in each repository: leave use_worktree on`],
    ["merges_into", { ...ok, merges_into: "HE-3" }, `also_in: ${S} can't merge into another task: each of its tasks merges into its own project's base branch`],
    ["start branch", { ...ok, start_from: "branch:dev" }, `also_in: ${S} can't start from elsewhere: ${F}`],
    ["start commit", { ...ok, start_from: { type: "commit", commit: "abc" } }, `also_in: ${S} can't start from elsewhere: ${F}`],
    ["desc only", { project_id: project, description: "Do it" }, `title: ${S} needs a title: its tasks and its pen are named after it`],
  ]
  it.each(cases)("%s", (_what, input, expected) => eq(refusal(input), expected))

  it("takes seven other projects at most", () => {
    eq(refusal(ok, ["A", "B", "C", "D", "E", "F", "G"]), "ok")
    eq(refusal(ok, ["A", "B", "C", "D", "E", "F", "G", "H"]), `also_in: ${S} takes 7 other projects at most`)
  })
})

describe("leaving a set and merge waiting (HE-119)", () => {
  const done: Partial<Task> = { status: "done", resolution: "not_done" }
  const cases: ReadonlyArray<readonly [string, ReadonlyArray<Task>, string, "deleted" | "closed", ReadonlyArray<string>]> = [
    ["lead deleted: next by creation leads", [lead(), follower("b"), follower("c"), follower("d")], "a", "deleted", ["b→null", "c→b", "d→b"]],
    ["lead closed: next leads, closed lead follows", [lead(), follower("b"), follower("c")], "a", "closed", ["b→null", "c→b", "a→b"]],
    ["next closed: next open one leads", [lead(), follower("b", done), follower("c"), follower("d")], "a", "deleted", ["b→c", "c→null", "d→c"]],
    ["none open, deleted: next leads anyway", [lead(), follower("b", done), follower("c", done)], "a", "deleted", ["b→null", "c→b"]],
    ["none open, closed: still leads", [lead(), follower("b", done)], "a", "closed", []],
    ["two left, lead deleted: other is ordinary", [lead(), follower("b")], "a", "deleted", ["b→null"]],
    ["two left, lead closed: other leads", [lead(), follower("b")], "a", "closed", ["b→null", "a→b"]],
    ["follower deleted: no change", [lead(), follower("b"), follower("c")], "b", "deleted", []],
    ["follower closed: no change", [lead(), follower("b")], "b", "closed", []],
    ["task in no set", [lead()], "a", "deleted", []],
  ]
  it.each(cases)("%s", (_what, set, gone, how, expected) => {
    const g = set.find((t) => t.id === gone) ?? assert.fail("no such task")
    deq(write(handOnSet(set, g, how)), expected)
  })

  it("waits for open tasks not ready for merge or pending approval", () => {
    const leading = lead({ status: "ready_for_merge", merging: true })
    const set = [
      leading,
      follower("b", { status: "in_review" }),
      follower("c", { status: "ready_for_merge", merging: true }),
      follower("d", { status: "ready_for_merge", merging: true, merge_approval: "pending" }),
      follower("e", { status: "done", resolution: "not_done" }),
      follower("f", { status: "done", resolution: "done" }),
    ]
    deq(ids(setWaitsFor(set, leading)), ["b", "d"])
    deq(ids(setOf([...set, task("x")], follower("c"))), ["a", "b", "c", "d", "e", "f"])
    deq(ids(setOf(set, task("x"))), ["x"])
  })
})
