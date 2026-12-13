import { assert, describe, it } from "@effect/vitest"
import { ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { activeMerge, heldReasonOf, mergeLane, queuedMerges, stackLine, stackOf, stackRunLanes, stackState } from "../tasks/lanes.ts"
import { awaitsApprovals, decideLanes, settleStackRuns } from "./decide.ts"
import type { LaneFacts } from "./decide.ts"
import { task } from "./tests/rows.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const AT = Timestamp.make("2026-11-01T10:00:00.000Z")
const queued: Partial<Task> = { status: "ready_for_merge", merging: true }
const merging: Partial<Task> = { status: "ready_for_merge", merging: true, running: true }
const merged: Partial<Task> = { status: "done", resolution: "done" }
const closed: Partial<Task> = { status: "done", resolution: "not_done" }
const into = (id: string): Partial<Task> => ({ merges_into: TaskId.make(id), start_from: { type: "task", task_id: TaskId.make(id) } })
const on = (id: string): Partial<Task> => ({ start_from: { type: "task", task_id: TaskId.make(id) }, base_branch: `ia/x-${id}` })
const slotRows = (a: Partial<Task>) => [task("a", a), task("b", queued)]
const stackLevel = (over: Partial<Task> = {}) => task("l", { ...queued, ...on("b"), ...over })
const ids = (rows: ReadonlyArray<Task> | undefined) => rows?.map((t) => t.id)

const planIds = (tasks: ReadonlyArray<Task>, over: Partial<LaneFacts> = {}) => {
  const p = decideLanes({ tasks, finished: new Set(), archived: false, approvalRequired: false, sets: [], ...over })
  return {
    leaveRun: p.leaveRun.map((l) => `${l.id}${l.said ? "!" : ""}`),
    summarise: p.summarise.map((t) => String(t.id)),
    start: p.start.map((t) => String(t.id)),
  }
}
const none = { leaveRun: [] as Array<string>, summarise: [] as Array<string>, start: [] as Array<string> }
const start = (...s: Array<string>) => ({ ...none, start: s })

describe("lanes", () => {
  it("resolves merge lanes for direct targets, chains, and stack levels", () => {
    const [t, a, o, c, b, x, l] = [task("t"), task("a", into("t")), task("o"), task("c"), task("b", into("c")), task("x", into("b")), task("l", on("b"))]
    eq([mergeLane([t, a, o], a), mergeLane([t, a, o], o)], ["t", null])
    eq([mergeLane([c, b, x], x), mergeLane([c, task("b", { ...into("c"), ...merged }), x], x)], ["b", "c"])
    eq([mergeLane([task("c", merged), task("b", { ...into("c"), ...merged }), x], x), mergeLane([task("t", closed), a], a)], [null, null])
    eq([mergeLane([t, task("b", { ...into("t"), ...merged }), l], l), mergeLane([t, task("b", into("t")), l], l)], ["t", null])
  })

  it("the slot: merging and running or waiting on the user, not waiting for approval; or handed to a workflow", () => {
    const handoff = { status: "ready_for_merge" as const, merging: false }
    eq(
      [
        activeMerge(slotRows(merging), null, new Set())?.id ?? null,
        activeMerge(slotRows({ status: "needs_attention", merging: true }), null, new Set())?.id ?? null,
        activeMerge(slotRows({ ...merging, merge_approval: "pending" }), null, new Set()),
        activeMerge(slotRows({ status: "needs_attention", merging: true, merge_approval: "pending" }), null, new Set()),
        activeMerge(slotRows(handoff), null, new Set(["a"]))?.id ?? null,
        activeMerge(slotRows(handoff), null, new Set()),
        activeMerge([task("t"), task("a", { ...merging, ...into("t") })], null, new Set()),
      ],
      ["a", "a", null, null, "a", null, null],
    )
  })
})

describe("what the merge queue starts", () => {
  it("one at a time per lane, in column order; a merge into the base branch doesn't wait for one into a task", () => {
    const [t, a, b, o] = [task("t"), task("a", { ...queued, ...into("t") }), task("b", { ...queued, ...into("t") }), task("o", queued)]
    eq(planIds([t, a, b, o]), start("a", "o"))
    eq(planIds([t, task("a", { ...merging, ...into("t") }), b, o]), start("o"))
    eq(planIds([t, task("a", { ...into("t"), ...merged }), b]), start("b"))
    eq(planIds([task("c", { ...queued, position: 1 }), task("d", { ...queued, position: 0 })]), start("d"))
  })

  it("a merge that needs changes lets the queue go, and rejoins it at the back", () => {
    const b = task("b", { ...queued, position: 2 })
    eq(planIds([task("a", { ...merging, position: 1 }), b]), none)
    eq(planIds([task("a", { status: "in_progress", remerge: true, running: true, position: 1 }), b]), start("b"))
    eq(planIds([task("a", { status: "needs_attention", remerge: true, position: 1 }), b]), start("b"))
    eq(planIds([task("a", { ...queued, position: 3 }), task("b", { ...merging, position: 2 })]), none)
    eq(ids(queuedMerges([task("a", { ...queued, position: 3 }), b], null, false)), ["b", "a"])
  })

  it("a merge waiting on the user holds its lane; usage-limited and archived projects wait", () => {
    const b = task("b", queued)
    eq(planIds([task("a", { status: "needs_attention", merging: true, attention_reason: "Which way?" }), b]), none)
    eq(planIds([task("a", { status: "needs_attention", merging: true, limit_reset_at: AT }), b]), none)
    eq(planIds([task("a", queued)], { archived: true }), none)
  })

  it("a merge needing approval is summarised whatever the slot, and out of the queue meanwhile; approved, it merges", () => {
    eq(planIds([task("a", merging), task("b", queued)], { approvalRequired: true }), { ...none, summarise: ["b"] })
    eq(
      planIds([task("b", { ...merging, merge_approval: "pending" }), task("c", { ...queued, merge_approval: "approved" })], { approvalRequired: true }),
      start("c"),
    )
    eq(planIds([task("b", { ...queued, merge_approval: "approved" })], { approvalRequired: true }), start("b"))
    eq(planIds([task("b", { ...queued, merge_approval: "approved" })], { approvalRequired: false }), start("b"))
  })

  it("closing or deleting the target holds the tasks merging into it, out of the queue", () => {
    const [a, x] = [task("a", { ...queued, ...into("t") }), task("x", { ...queued, ...into("b") })]
    eq([planIds([task("t", closed), a]), planIds([a]), planIds([task("t", merged), a])], [none, none, start("a")])
    eq(
      [heldReasonOf([task("t", closed), a], a), heldReasonOf([a], a), heldReasonOf([task("c", closed), task("b", { ...into("c"), ...merged }), x], x)],
      [
        "X-t, which this task merges into, was closed without being merged: choose where it merges now",
        "The task this one merges into was deleted: choose where it merges now",
        "X-c, which this task merges into, was closed without being merged: choose where it merges now",
      ],
    )
  })

  it("a stack level waits for the level below, then for its restack, and then merges in its lane", () => {
    assert.strictEqual(stackState([task("b"), stackLevel()], stackLevel()), "open")
    for (const rows of [
      [task("b"), stackLevel()],
      [task("b", merged), stackLevel({ restack: "due" })],
      [task("b", merged), stackLevel({ restack: "conflict" })],
      [task("b", closed), stackLevel()],
    ])
      eq(planIds(rows), none)
    eq(planIds([task("b", merged), stackLevel()]), start("l"))
    eq(
      [heldReasonOf([task("b", closed), stackLevel()], stackLevel()), heldReasonOf([stackLevel()], stackLevel())],
      [
        "X-b, which this task lands after, was closed without being merged: choose where it merges now",
        "The task this one lands after was deleted: choose where it merges now",
      ],
    )
  })
})

describe("a stack merging as one run", () => {
  const run = "run1"
  const bottom = (over: Partial<Task> = {}) => task("a", { ...queued, stack_run: run, position: 5, ...over })
  const middle = (over: Partial<Task> = {}) => task("b", { ...queued, ...on("a"), stack_run: run, position: 6, ...over })
  const top = (over: Partial<Task> = {}) => task("c", { ...queued, ...on("b"), stack_run: run, position: 7, ...over })
  const other = task("o", { ...queued, position: 1 })

  it("merges bottom first with nothing between its levels", () => {
    eq(planIds([other, bottom(), middle(), top()]), start("o"))
    eq(planIds([other, bottom({ running: true })]), none)
    const restacking = [other, bottom(merged), middle({ restack: "due" }), top()]
    eq([planIds(restacking), stackRunLanes(restacking).get("")], [none, run])
    eq(planIds([other, bottom(merged), middle(), top()]), start("b"))
    eq(planIds([other, bottom(merged), middle(merged), top(merged)]), { leaveRun: ["a", "b", "c"], summarise: [], start: ["o"] })
  })

  it("a level that steps out, is denied or can't be restacked takes the levels above out of the run and frees the lane", () => {
    const rows = [other, bottom(merged), middle({ status: "in_progress", merging: false, remerge: true, stack_run: null }), top()]
    eq(settleStackRuns(rows), [
      { id: TaskId.make("a"), said: false },
      { id: TaskId.make("c"), said: true },
    ])
    eq(planIds(rows), { leaveRun: ["a", "c!"], summarise: [], start: ["o"] })
  })

  it("its levels are all summarised for approval before the first merges; it starts once none is pending", () => {
    eq(planIds([bottom(), middle(), top()], { approvalRequired: true }), { ...none, summarise: ["b", "c", "a"] })
    const approved = { merge_approval: "approved" as const }
    const waiting = [bottom(approved), middle({ merge_approval: "pending", status: "needs_attention" }), top(approved)]
    assert.isTrue(awaitsApprovals(waiting, bottom(approved), true))
    eq(planIds(waiting, { approvalRequired: true }), none)
    eq(planIds([bottom(approved), middle(approved), top(approved)], { approvalRequired: true }), start("a"))
  })
})

describe("stacks", () => {
  it("a stack is its bottom and everything landing after it; its main line follows GitHub's stack, else the lowest number", () => {
    const [a, b, c, d] = [task("a"), task("b", on("a")), task("c", on("b")), task("d", { ...on("b"), github_stack: 4 })]
    const rows = [a, b, c, d]
    eq([ids(stackOf(rows, c)?.levels), stackOf(rows, d)?.bottom.id], [["a", "b", "c", "d"], "a"])
    eq(
      [ids(stackLine(rows, c)), ids(stackLine([a, b, c], a)), stackOf([a, task("m", into("a"))], a), ids(stackLine([a], a))],
      [["a", "b", "d"], ["a", "b", "c"], null, ["a"]],
    )
  })
})

const setFollower = (id: string, over: Partial<Task> = {}) => task(id, { project_id: ProjectId.make("other"), lead_id: TaskId.make("a"), ...over })

describe("sets across repositories (HE-119)", () => {
  const wait: Partial<Task> = { status: "in_review" }
  const pending: Partial<Task> = { ...queued, merge_approval: "pending" }
  const cases: ReadonlyArray<readonly [string, Partial<Task>, Partial<Task>, Partial<Task>, ReadonlyArray<string>, boolean?, ReadonlyArray<string>?]> = [
    ["the whole set in Ready for merge: it merges", queued, queued, queued, ["a"]],
    ["one still in review: it waits", queued, queued, wait, []],
    ["one in To do: it waits", queued, { status: "todo" }, queued, []],
    ["one closed as not done doesn't count", queued, closed, queued, ["a"]],
    ["one closed as won't fix doesn't count", queued, { status: "done", resolution: "wont_fix" }, queued, ["a"]],
    ["one merged already doesn't count", queued, merged, queued, ["a"]],
    ["the others merging in their own projects count", queued, merging, { ...merging, running: false, status: "ready_for_merge" }, ["a"]],
    ["one waiting for the user's approval: it waits", queued, pending, queued, []],
    ["one approved: it merges", queued, { ...queued, merge_approval: "approved" }, queued, ["a"]],
    ["one whose merge failed (needs attention, still merging): it waits", queued, { ...merging, status: "needs_attention", running: false }, queued, []],
    ["one that stepped out to make changes: it waits", queued, { status: "in_progress", remerge: true }, queued, []],
    ["a follower waits for its lead too", wait, queued, queued, []],
    ["waiting, its merge is still summarised for approval", queued, wait, queued, [], true, ["a"]],
  ]
  for (const [what, aO, cO, dO, st, approval, summarise] of cases) {
    it(what, () => {
      const a = task("a", aO)
      const sets = [a, setFollower("c", cO), setFollower("d", dO)]
      eq(planIds([a], { sets, approvalRequired: approval === true }), { ...none, start: [...st], summarise: [...(summarise ?? [])] })
    })
  }

  it("a waiting set's task lets the next in its lane merge, followers wait for leads, and solo tasks don't wait", () => {
    const [a, b, c] = [task("a", { ...queued, position: 1 }), task("b", { ...queued, position: 2 }), task("c", { ...queued, lead_id: TaskId.make("a") })]
    eq(planIds([a, b], { sets: [a, setFollower("c", wait)] }).start, ["b"])
    eq(planIds([c], { sets: [task("a", { ...queued, project_id: ProjectId.make("other") }), c] }).start, ["c"])
    eq(planIds([c], { sets: [task("a", { project_id: ProjectId.make("other") }), c] }).start, [])
    eq(planIds([task("x", queued)], { sets: [task("a", wait), setFollower("c", wait)] }).start, ["x"])
  })
})
