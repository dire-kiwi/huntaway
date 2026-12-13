import { assert, describe, it } from "@effect/vitest"
import { TaskId } from "@huntaway/contracts"
import type { Status } from "@huntaway/contracts"
import type { FinishDecision } from "./finish.ts"
import { awaitsLead, decideFollowers, isLead, leadFinished, takesGrant } from "./sets.ts"
import type { FollowerFacts, FollowerMove } from "./sets.ts"

const LEAD = TaskId.make("lead")
type Decision = Pick<FinishDecision, "columns" | "review" | "workDone">
const end = (name: string, finished: boolean, over: Partial<Decision> = {}): readonly [string, Decision, boolean] => [
  name,
  { columns: { running: false }, review: false, workDone: false, ...over },
  finished,
]
const ends = [
  end("to In review", true, { columns: { running: false, status: "in_review" } }),
  end("held in In progress for its review (HE-66)", true, { columns: { running: false, status: "in_progress" }, review: true }),
  end("handed to its workflow's column", true, { workDone: true }),
  end("a question, a failure or a stop", false, { columns: { running: false, status: "needs_attention" } }),
  end("held in In progress to finish its todo list", false),
  end("back in the merge queue", false, { columns: { running: false, status: "ready_for_merge" } }),
  end("a compaction", false),
]
const follower = (id: string, status: Status, work: boolean, running = false): FollowerFacts => ({
  task: { id: TaskId.make(id), kind: "task", lead_id: LEAD, status, running },
  work,
})

describe("a set's lead's run", () => {
  it("leads when it has the set's branch and no lead; a follower waits for it in To do with no run of its own", () => {
    assert.deepStrictEqual(
      [
        { kind: "task" as const, lead_id: null, set_branch: "ia/api-1-x" },
        { kind: "task" as const, lead_id: LEAD, set_branch: "ia/api-1-x" },
        { kind: "task" as const, lead_id: null, set_branch: null },
        { kind: "review" as const, lead_id: null, set_branch: "ia/api-1-x" },
      ].map(isLead),
      [true, false, false, false],
    )
    const f = { kind: "task" as const, lead_id: LEAD, status: "todo" as Status, running: false, worktree_state: "ready" as const, worktree_path: "/w/1" }
    assert.deepStrictEqual(
      [f, { ...f, running: true }, { ...f, status: "in_review" as Status }, { ...f, worktree_state: "error" as const }, { ...f, lead_id: null }].map((t) => [
        awaitsLead(t),
        takesGrant(t),
      ]),
      [
        [true, true],
        [false, false],
        [false, false],
        [true, false],
        [false, false],
      ],
    )
  })

  it("finishes its work wherever it would have gone to In review before HE-66's hold", () => {
    for (const [name, decision, finished] of ends) assert.strictEqual(leadFinished(decision), finished, name)
  })

  it("moves the followers waiting for it on their work, only when it ends with its work finished", () => {
    const followers = [
      follower("commits", "todo", true),
      follower("uncommitted", "todo", true),
      follower("nothing", "todo", false),
      follower("reviewed", "in_review", true),
      follower("own run", "todo", true, true),
      follower("closed", "done", false),
    ]
    const expected: ReadonlyArray<FollowerMove> = [
      { _tag: "Review", task: TaskId.make("commits") },
      { _tag: "Review", task: TaskId.make("uncommitted") },
      { _tag: "Close", task: TaskId.make("nothing") },
    ]
    for (const [name, decision, finished] of ends) assert.deepStrictEqual(decideFollowers(decision, followers), finished ? expected : [], name)
    assert.deepStrictEqual(decideFollowers(ends[0]?.[1] ?? { columns: { running: false }, review: false, workDone: false }, []), [])
  })
})
