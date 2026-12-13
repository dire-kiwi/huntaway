import { describe, it } from "@effect/vitest"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { task } from "../merge/tests/rows.ts"
import { settleThreads } from "./StackThreads.ts"
import { deq } from "./tests/helpers.ts"

const T = (id: string) => TaskId.make(id)
const on = (id: string, below: string, over: Partial<Task> = {}) => task(id, { start_from: { type: "task", task_id: T(below) }, ...over })
const thread = (id: string, under: string, made = "2026-11-01T10:00:00.000Z") =>
  task(id, { task_type: "stack", parent_id: T(under), created_at: Timestamp.make(made) })
const check = (
  rows: ReadonlyArray<Task>,
  before: Task | null,
  after: Task | null,
  moves: ReadonlyArray<readonly [string, string]>,
  drops: ReadonlyArray<string> = [],
) => deq(settleThreads(rows, before, after), { moves: moves.map(([id, to]) => ({ id: T(id), to: T(to) })), drops: drops.map(T) })

describe("settleThreads", () => {
  it("moves, keeps, or drops stack threads across deletes, splits, joins, and late events", () => {
    const [a, b] = [task("a"), on("b", "a")]
    check([a, on("c", "b"), thread("s", "a")], b, null, [["s", "c"]])
    check([a, on("c", "b"), on("d", "c"), thread("s", "a")], b, null, [["s", "c"]])
    check([task("z"), on("a", "z"), on("c", "b"), thread("s", "z")], on("b", "a"), null, [])
    check([a, on("c", "b"), thread("s", "a")], null, b, [])
    check([task("z"), on("a", "z"), on("b", "a"), thread("s", "a")], a, on("a", "z"), [["s", "z"]])
    check([a, task("b"), on("c", "b"), thread("s", "a")], b, task("b"), [["s", "b"]])
    const closed = on("c", "b", { status: "done", resolution: "not_done" })
    check([a, closed, thread("s", "c")], on("c", "b"), closed, [], ["s"])
    const join = [a, b, on("c", "b"), on("d", "c")]
    check([...join, thread("s", "a", "2026-11-02T10:00:00.000Z"), thread("t", "c")], task("c"), on("c", "b"), [["t", "a"]], ["s"])
    check([...join, thread("s", "a"), thread("t", "c", "2026-11-02T10:00:00.000Z")], task("c"), on("c", "b"), [], ["t"])
    const merged = { status: "done", resolution: "done" } as const
    check([task("a", merged), on("b", "a", merged), task("c"), on("d", "c"), thread("s", "a")], on("c", "b"), task("c"), [["s", "c"]])
  })
})
