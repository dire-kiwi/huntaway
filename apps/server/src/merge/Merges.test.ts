import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, FileSystem, Schema } from "effect"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent, git } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { Questions } from "../permissions/Questions.ts"
import { Actor } from "../platform/Changes.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { RunEnds } from "../runs/RunEnds.ts"
import { RunOutput } from "../runs/RunOutput.ts"
import { Runs } from "../runs/Runs.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { MergeGate } from "./MergeGate.ts"
import { Merges } from "./Merges.ts"
import * as M from "./tests/rows.ts"

Object.assign(process.env, { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" })
const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const test = <A, E>(name: string, body: Effect.Effect<A, E, M.BoardR>, config: Partial<ServerConfigShape> = {}) => it.effect(name, () => M.board(body, config))

const taskWithWork = (project: Project, title: string, into?: Task) =>
  Effect.gen(function* () {
    const created = yield* (yield* Tasks)
      .create({ project_id: project.id, title, ...(into === undefined ? {} : { merges_into: into.id }) }, Actor.user)
      .pipe(Effect.orDie)
    const t = yield* (yield* Worktrees).setup(created.id).pipe(Effect.orDie)
    yield* git(t.worktree_path ?? "", ["commit", "-q", "--allow-empty", "-m", title])
    yield* change(t.id, { status: "in_review" })
    return yield* reload(t.id)
  })

const approvalCards = (id: TaskId) =>
  Effect.map(Effect.flatMap(Threads, (t) => t.stored(id)).pipe(Effect.orDie), (s) =>
    s.requests.flatMap((r) =>
      r.type === "question" && r.metadata?.["merge_approval"] === true
        ? [{ id: r.id, state: r.resolution === undefined ? "pending" : r.resolution.outcome === "answer" ? "answered" : (r.resolution.message ?? "") }]
        : [],
    ),
  )

const RESULT = { type: "result", subtype: "success", is_error: false, result: "Done", session_id: "s1", total_cost_usd: 0, usage: {} }
const Json = Schema.fromJsonString(Schema.Unknown)

const runsWell = (id: TaskId) =>
  Effect.gen(function* () {
    const agent: FakeAgent = yield* fakeAgent({ task: id })
    yield* change(id, { running: true })
    yield* agent.write([RESULT])
    const end = Number((yield* (yield* FileSystem.FileSystem).stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size)
    yield* (yield* RunOutput).handle(yield* agent.row, yield* Schema.encodeEffect(Json)(RESULT).pipe(Effect.orDie), end)
    yield* (yield* RunEnds).ended({ _tag: "RunExited", run: agent.run.id, task: id, exit: { code: 0, signal: null }, errorTail: "" })
    yield* M.settle()
  })

describe("the merge queue", () => {
  test(
    "ready for merge queues the merge even before agents can run",
    Effect.gen(function* () {
      const { project } = yield* M.initProject({ key: "X" })
      const t = yield* taskWithWork(project, "a")
      yield* M.moveTask(t.id, "ready_for_merge")
      const now = yield* reload(t.id)
      eq([now.status, now.merging, now.running], ["ready_for_merge", true, false])
      assert.include(
        yield* M.notices(t.id),
        "Agents can't run on this host yet (no Claude Code or Codex found), so the task waits in the merge queue until they can",
      )
    }),
    { noAgents: true },
  )

  test(
    "tasks merging into one task merge one at a time in a lane of their own, and missing target branch holds the lane",
    Effect.gen(function* () {
      const { project } = yield* M.initProject({ key: "X" })
      const target = yield* taskWithWork(project, "Target")
      const [a, b, other] = [yield* taskWithWork(project, "A", target), yield* taskWithWork(project, "B", target), yield* taskWithWork(project, "Other")]
      yield* M.moveTask(a.id, "ready_for_merge")
      assert.include(yield* M.lastPrompt(a.id), `This task merges into X-1 ("Target", in review): its work goes onto X-1's branch \`${target.branch}\``)
      const aNow = yield* reload(a.id)
      eq([aNow.status, aNow.merging], ["needs_attention", true])
      yield* M.moveTask(b.id, "ready_for_merge")
      eq([(yield* reload(b.id)).status, yield* M.lastPrompt(b.id)], ["ready_for_merge", ""])
      yield* M.moveTask(other.id, "ready_for_merge")
      assert.include(yield* M.lastPrompt(other.id), "Merge branch `ia/x-4-other` into `master`")
      yield* M.moveTask(a.id, "done")
      assert.include(yield* M.lastPrompt(b.id), "This task merges into X-1")

      const t2 = yield* taskWithWork(project, "Target2")
      const c = yield* taskWithWork(project, "C", t2)
      yield* change(t2.id, { branch: null })
      yield* M.moveTask(c.id, "ready_for_merge")
      const cn = yield* reload(c.id)
      eq(
        [cn.status, cn.merging, cn.attention_reason],
        ["needs_attention", true, "Couldn't start the merge: X-5, which this task merges into, has no branch yet: start it (or set up its worktree) first"],
      )
    }),
  )

  test(
    "a merge that needs changes lets the queue go and rejoins it at the back; queued messages are refused",
    Effect.gen(function* () {
      const { project } = yield* M.initProject({ key: "X" })
      const [a, b] = [yield* taskWithWork(project, "a"), yield* taskWithWork(project, "b")]
      yield* change(a.id, { status: "ready_for_merge", merging: true, running: true, position: 1 })
      yield* change(b.id, { status: "ready_for_merge", merging: true, position: 2 })
      yield* (yield* Merges).reconcileLane(project.id)
      assert.strictEqual(yield* M.lastPrompt(b.id), "")
      const sent = yield* Effect.exit((yield* Runs).send(b.id, { text: "hi", source: "user" }))
      assert.isTrue(Exit.isFailure(sent))
      assert.include(M.failure(sent), 'this task is queued to merge after "a"')

      assert.isTrue(Exit.isFailure(yield* Effect.exit(M.updateTask(a.id, { status: "in_review", remerge: true }, { _tag: "Agent", task_id: a.id }))))
      const out = yield* M.updateTask(a.id, { status: "in_progress", remerge: true }, { _tag: "Agent", task_id: a.id }).pipe(Effect.orDie)
      eq([out.status, out.merging, out.remerge], ["in_progress", false, true])
      assert.isTrue(Exit.isFailure(yield* Effect.exit(M.updateTask(b.id, { status: "in_progress", remerge: true }))))
      yield* M.settle()
      assert.include(yield* M.notices(a.id), "Stepped out of the merge queue to make changes; it rejoins the queue when its agent is done")
      assert.include(yield* M.lastPrompt(b.id), "Merge branch")
      yield* change(a.id, { running: false })
      yield* runsWell(a.id)
      const back = yield* reload(a.id)
      eq([back.status, back.merging, back.remerge, yield* M.lastPrompt(a.id)], ["ready_for_merge", true, false, ""])
      assert.include(yield* M.notices(a.id), "Back in the merge queue")
    }),
  )
})

describe("the merge gate", () => {
  test(
    "a merge waits for the user's approval of its summary, and doesn't hold the lane meanwhile",
    Effect.gen(function* () {
      const { project } = yield* M.initProject({ key: "X" })
      yield* (yield* Profiles).update(project.profile_id, { merge_approval: true }).pipe(Effect.orDie)
      const [gate, questions] = [yield* MergeGate, yield* Questions]
      let t = yield* taskWithWork(project, "a")
      assert.include((yield* gate.blocked(t.id)) ?? "", "merges in this project need the user's approval")

      yield* M.updateTask(t.id, { status: "ready_for_merge" }).pipe(Effect.orDie)
      yield* (yield* Reactor).idle
      t = yield* reload(t.id)
      eq([t.status, t.merging, t.merge_approval], ["ready_for_merge", true, "pending"])
      assert.include(yield* M.lastPrompt(t.id), "Do not merge yet")
      assert.isTrue(((yield* gate.blocked(t.id)) ?? "").startsWith("Merging is disabled: the user hasn't approved this merge yet"))
      yield* M.settle()

      yield* change(t.id, { status: "ready_for_merge", attention_reason: null })
      yield* runsWell(t.id)
      t = yield* reload(t.id)
      eq([t.status, t.merging, t.merge_approval, t.attention_reason], ["needs_attention", true, "pending", "Approve or deny the merge"])
      const cards = yield* approvalCards(t.id)
      eq(
        cards.map((c) => c.state),
        ["pending"],
      )

      const other = yield* taskWithWork(project, "b")
      yield* change(other.id, { status: "ready_for_merge", merging: true, merge_approval: "approved" })
      yield* (yield* Merges).reconcileLane(project.id)
      assert.include(yield* M.lastPrompt(other.id), "The user approved the merge.")
      yield* M.settle()
      yield* M.moveTask(other.id, "done")

      const card = cards[0]?.id ?? assert.fail("no card")
      yield* questions.answer(t.id, card, { choices: ["Approve"] }).pipe(Effect.orDie)
      yield* (yield* Reactor).idle
      t = yield* reload(t.id)
      eq([t.merging, t.merge_approval, (yield* approvalCards(t.id)).map((c) => c.state), yield* gate.blocked(t.id)], [true, "approved", ["answered"], null])
      assert.include(yield* M.lastPrompt(t.id), "The user approved the merge.")
      assert.include(yield* M.notices(t.id), "Merge approved: it merges once no other task in the project is merging")
      assert.isTrue(Exit.isFailure(yield* Effect.exit(questions.answer(t.id, card, { choices: ["Deny"] }))), "answered once")
      yield* M.settle()
      t = yield* M.updateTask(t.id, { status: "in_review" }).pipe(Effect.orDie)
      assert.isNull(t.merge_approval)
      assert.isNotNull(yield* gate.blocked(t.id))
    }),
  )

  test(
    "a denied merge goes back to review; moved again, it's summarised again and the old card is replaced",
    Effect.gen(function* () {
      const { project } = yield* M.initProject({ key: "X" })
      yield* (yield* Profiles).update(project.profile_id, { merge_approval: false }).pipe(Effect.orDie)
      yield* (yield* Projects).update(project.id, { merge_approval: true }).pipe(Effect.orDie)
      let t = yield* taskWithWork(project, "a")
      yield* M.moveTask(t.id, "ready_for_merge")
      yield* change(t.id, { running: true })
      assert.include(
        M.failure(yield* Effect.exit(M.updateTask(t.id, { status: "in_progress", remerge: true }, { _tag: "Agent", task_id: t.id }))),
        "the merge hasn't been approved yet",
      )
      yield* change(t.id, { running: false, status: "ready_for_merge", attention_reason: null })
      yield* runsWell(t.id)
      const [card] = yield* approvalCards(t.id)
      t = yield* (yield* Questions).answer(t.id, card?.id ?? "", { choices: ["Deny"] }).pipe(Effect.orDie)
      eq([t.status, t.merging, t.merge_approval, t.running], ["in_review", false, null, false])
      assert.include(yield* M.notices(t.id), "Merge denied: back in review")
      yield* M.settle()

      yield* M.moveTask(t.id, "ready_for_merge")
      yield* change(t.id, { status: "ready_for_merge", attention_reason: null })
      yield* runsWell(t.id)
      yield* M.moveTask(t.id, "in_review")
      yield* M.moveTask(t.id, "ready_for_merge")
      t = yield* reload(t.id)
      eq([t.merge_approval, (yield* approvalCards(t.id)).map((c) => c.state)], ["pending", ["answered", "Replaced by a later question"]])
    }),
  )
})
