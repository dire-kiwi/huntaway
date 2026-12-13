import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Option } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import { Reactor } from "../lifecycle/Reactor.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { compactIdle } from "./Compaction.ts"
import { RunEnds } from "./RunEnds.ts"
import { RunInput } from "./RunInput.ts"
import { RunRepo } from "./RunRepo.ts"
import { Runs } from "./Runs.ts"
import * as H from "./tests/helpers.ts"

const { AT, boardTest, ended, getTask: task, items, notices, OK, output, runningAgent: running, send } = H
const project = H.insertProject({ name: "Web", key: "WEB" })
const newTask = (columns: Parameters<typeof H.newTask>[0] = {}) => H.newTask({ running: true, session: "s1", ...columns })
const column = (t: Task) => [t.running, t.status, t.attention_reason]
const result = (subtype: string, more: Record<string, unknown> = {}) => H.claudeResult(subtype, 0, more)

describe("the end of a run", () => {
  boardTest("an ended run's task goes to its column: review, stopped, failed, a question", function* () {
    const ok = yield* running()
    yield* output(ok.agent, [result("success")])
    yield* ended(ok.agent)
    assert.deepStrictEqual([column(yield* task(ok.task)), (yield* ok.agent.row).phase], [[false, "in_review", null], "exited"])

    const stopped = yield* running()
    yield* (yield* Runs).stop(stopped.task)
    yield* output(stopped.agent, [result("error_during_execution")])
    yield* ended(stopped.agent)
    assert.deepStrictEqual([column(yield* task(stopped.task)), yield* notices(stopped.task)], [[false, "needs_attention", "Stopped by user"], ["Run stopped"]])

    const failed = yield* running()
    yield* ended(failed.agent, { code: 1, signal: null })
    assert.deepStrictEqual(column(yield* task(failed.task)), [false, "needs_attention", "Run failed: the agent exited with code 1"])

    const asked = yield* running()
    yield* (yield* RunRepo).update(asked.agent.run.id, { attention: "Which one?" })
    yield* output(asked.agent, [result("success")])
    yield* ended(asked.agent)
    assert.deepStrictEqual(column(yield* task(asked.task)), [false, "needs_attention", "Which one?"])
    yield* ended(asked.agent)
    assert.deepStrictEqual(yield* notices(asked.task), [])
  })

  boardTest("the assistant waits for the next message; a compaction leaves the card where it was", function* () {
    const assistant = yield* running({ task: yield* newTask({ type: "assistant" }) })
    yield* output(assistant.agent, [result("success")])
    yield* ended(assistant.agent)
    assert.strictEqual((yield* task(assistant.task)).status, "todo")
    const compacted = yield* running({ task: yield* newTask({ status: "in_review" }), kind: "compact", input: false })
    yield* ended(compacted.agent, { code: 1, signal: null })
    assert.deepStrictEqual([column(yield* task(compacted.task)), yield* notices(compacted.task)], [[false, "in_review", null], ["Compacting failed"]])
  })

  boardTest("messages the agent never took in go to the next run, ahead of what was queued since", function* () {
    const { task: id, agent } = yield* running()
    yield* send(id, "first")
    yield* send(id, "second", { source: "agent" })
    yield* (yield* RunInput).closeInput(agent.run.id)
    yield* send(id, "third")
    const repo = yield* TaskRepo
    yield* repo.write(id, { limit_reset_at: Timestamp.make("2999-01-01T00:00:00.000Z") }, AT)
    yield* ended(agent, { code: 1, signal: null })
    const t = yield* task(id)
    assert.deepStrictEqual(
      [t.steering, t.queued_message, (yield* repo.queued(id)).map((q) => q.source)],
      [[], "first\n\nsecond\n\nthird", ["user", "agent", "user"]],
    )
  })

  boardTest("a message queued during a run is sent as it ends: the task goes on running, not to its column", function* () {
    const { task: id, agent } = yield* running({ input: false })
    yield* send(id, "and then this")
    yield* output(agent, [result("success")])
    yield* ended(agent)
    const t = yield* task(id)
    assert.deepStrictEqual([t.running, t.status, t.queued_message], [true, "in_progress", null])
    const latest = yield* (yield* RunRepo).latest(id)
    assert.isTrue(Option.isSome(latest) && latest.value.id !== agent.run.id && latest.value.phase !== "exited")
  })

  boardTest("a message queued during a run waits for dependencies the task gained meanwhile", function* () {
    const pr = yield* project
    const dep = yield* newTask({ project: pr, status: "todo", running: false })
    const { task: id, agent } = yield* running({ task: yield* newTask({ project: pr }), input: false })
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET depends_on = ${`["${dep}"]`} WHERE id = ${id}`.pipe(Effect.orDie)
    yield* send(id, "and then this")
    yield* ended(agent)
    const t = yield* task(id)
    assert.deepStrictEqual(
      [t.running, t.waiting, t.status, t.queued_message, yield* (yield* Runs).isRunning(id)],
      [false, true, "in_progress", "and then this", false],
    )
  })

  boardTest("a run that ends after a later one started leaves the task's column to that one", function* () {
    const { task: id, agent } = yield* running()
    const later = yield* fakeAgent({ task: id })
    yield* ended(agent, { code: 1, signal: null })
    assert.deepStrictEqual(column(yield* task(id)), [true, "in_progress", null])
    yield* output(later, [result("success")])
    yield* ended(later)
    assert.deepStrictEqual(column(yield* task(id)), [false, "in_review", null])
  })

  boardTest("an unfinished todo list keeps the task in progress and asks its agent once; then it needs attention", function* () {
    const { task: id, agent } = yield* running()
    yield* (yield* TaskRepo).write(
      id,
      {
        todos: [
          { text: "one", status: "completed" },
          { text: "two", status: "pending" },
        ],
      },
      AT,
    )
    yield* output(agent, [result("success")])
    yield* ended(agent)
    const t = yield* task(id)
    assert.deepStrictEqual([t.running, t.status], [true, "in_progress"])
    const asked = (yield* items(id)).filter((i) => i.type === "user_message")
    assert.isTrue(asked.at(-1)?.type === "user_message" && asked.at(-1)?.text.startsWith("Your todo list still has unfinished items") === true)
    const latest = Option.getOrThrow(yield* (yield* RunRepo).latest(id))
    yield* (yield* Runs).launched(id)
    yield* (yield* RunEnds).ended({ _tag: "RunExited", run: latest.id, task: id, exit: OK, errorTail: "" })
    assert.strictEqual((yield* task(id)).status, "needs_attention")
  })
})

describe("after a restart", () => {
  boardTest("a turn that ended with nothing waiting ends the run (after BACKGROUND_GRACE); messages waiting still have STEER_GRACE", function* () {
    const [runs, repo, sql, input] = [yield* Runs, yield* RunRepo, yield* SqlClient.SqlClient, yield* RunInput]
    const [quiet, waiting, unsent] = [yield* running(), yield* running(), yield* running()]
    yield* send(waiting.task, "one more thing")
    yield* sql`INSERT INTO task_steers (id, seq, task_id, run_id, text, source, written, created_at)
      VALUES ('s1', 1, ${unsent.task}, ${unsent.agent.run.id}, 'not sent yet', 'user', 0, ${AT})`.pipe(Effect.orDie)
    for (const r of [quiet, waiting, unsent]) yield* repo.update(r.agent.run.id, { saw_result: true, between_turns: true })
    yield* runs.reattach
    assert.deepStrictEqual([yield* quiet.agent.inputClosed, yield* waiting.agent.inputClosed], [false, false])
    assert.deepStrictEqual((yield* unsent.agent.input).at(-1), { type: "user", uuid: "s1", message: { role: "user", content: "not sent yet" } })
    assert.isTrue((yield* task(unsent.task)).steering[0]?.written ?? false)
    yield* TestClock.adjust("30 seconds")
    yield* input.settled(waiting.agent.run.id, "steer")
    yield* input.settled(unsent.agent.run.id, "steer")
    assert.deepStrictEqual([yield* waiting.agent.inputClosed, yield* unsent.agent.inputClosed], [true, true])
    yield* TestClock.adjust("90 seconds")
    yield* input.settled(quiet.agent.run.id, "grace")
    assert.isTrue(yield* quiet.agent.inputClosed)
    yield* runs.stop(quiet.task)
  })

  boardTest("a run mid-turn can still take a message at its next step; one an older build started takes none", function* () {
    const [busy, older] = [yield* running(), yield* running({ input: false })]
    yield* send(busy.task, "when you get to it")
    yield* (yield* Runs).reattach
    yield* TestClock.adjust("60 seconds")
    assert.deepStrictEqual([yield* busy.agent.inputClosed, (yield* task(older.task)).steerable, (yield* task(busy.task)).steerable], [false, false, true])
  })

  boardTest("a run that never started, and one from a newer build, end; a task running with no run needs attention", function* () {
    const [fs, repo, early, newer, orphan] = [yield* FileSystem.FileSystem, yield* RunRepo, yield* running(), yield* running(), yield* newTask()]
    yield* repo.setPhase(early.agent.run.id, "preparing")
    yield* fs.remove(`${early.agent.dir}/out.jsonl`).pipe(Effect.orDie)
    yield* fs.writeFileString(`${early.agent.dir}/spec.json`, "{}").pipe(Effect.orDie)
    yield* fs.writeFileString(`${newer.agent.dir}/run.json`, '{"format": 99}').pipe(Effect.orDie)
    yield* (yield* Runs).reattach
    yield* (yield* Reactor).idle
    assert.deepStrictEqual(
      [column(yield* task(early.task)), yield* early.agent.inputClosed, (yield* early.agent.row).phase],
      [[false, "needs_attention", "Run failed: Interrupted by a server restart before the agent started"], true, "exited"],
    )
    assert.deepStrictEqual(column(yield* task(newer.task)), [
      false,
      "needs_attention",
      "Run failed: This run was started by a newer huntaway; update this host to follow it",
    ])
    assert.deepStrictEqual(
      [column(yield* task(orphan)), yield* notices(orphan)],
      [[false, "needs_attention", "Interrupted by server restart"], ["Run interrupted by server restart"]],
    )
  })

  boardTest("a task whose dependencies are merged starts; one in an archived project waits on", function* () {
    const pr = yield* project
    const [dep, waiting] = [yield* newTask({ project: pr, status: "done", running: false }), yield* newTask({ project: pr, running: false })]
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET depends_on = ${`["${dep}"]`}, waiting = 1 WHERE id = ${waiting}`.pipe(Effect.orDie)
    yield* (yield* Runs).startUnblocked(pr)
    const t = yield* task(waiting)
    assert.deepStrictEqual([t.waiting, t.running], [false, true])
    assert.include(yield* notices(waiting), "Nothing it depends on is left to merge, so its agent is starting")
    assert.deepStrictEqual(
      (yield* items(waiting)).flatMap((i) => (i.type === "user_message" ? [i.text] : [])),
      ["The tasks this one was waiting for are merged (or no longer needed), so carry on with it."],
    )
  })

  boardTest("two passes that find the same waiting task start it once; a task deleted or no longer waiting is left alone", function* () {
    const [pr, sql, runs] = [yield* project, yield* SqlClient.SqlClient, yield* Runs]
    const [dep, waiting] = [yield* newTask({ project: pr, status: "done", running: false }), yield* newTask({ project: pr, running: false })]
    yield* sql`UPDATE tasks SET depends_on = ${`["${dep}"]`}, waiting = 1 WHERE id = ${waiting}`.pipe(Effect.orDie)
    yield* Effect.all([runs.startUnblocked(pr), runs.startUnblocked(null)], { concurrency: 2, discard: true })
    const t = yield* task(waiting)
    assert.deepStrictEqual([t.waiting, t.running, t.status, t.attention_reason], [false, true, "in_progress", null])
    assert.deepStrictEqual(
      (yield* notices(waiting)).filter((n) => n.startsWith("Nothing it depends on")),
      ["Nothing it depends on is left to merge, so its agent is starting"],
    )
    assert.strictEqual((yield* items(waiting)).filter((i) => i.type === "user_message").length, 1)
    yield* runs.startUnblocked(pr)
    assert.strictEqual((yield* items(waiting)).filter((i) => i.type === "user_message").length, 1)

    const taken = yield* newTask({ project: pr, running: false })
    yield* runs.startWaiting(taken)
    const after = yield* task(taken)
    assert.deepStrictEqual([after.running, after.status, after.attention_reason, yield* items(taken)], [false, "in_progress", null, []])
    yield* runs.startWaiting(TaskId.make("gone"))
  })

  boardTest("sessions are compacted once idle for 50 minutes, while their prompt cache is warm, and the card stays", function* () {
    const [sql, repo] = [yield* SqlClient.SqlClient, yield* RunRepo]
    const [idle, stale] = [yield* newTask({ status: "in_review", running: false }), yield* newTask({ status: "in_review", running: false })]
    const epoch = "1970-01-01T00:00:00.000Z"
    yield* sql`UPDATE tasks SET last_activity_at = ${epoch}`.pipe(Effect.orDie)
    yield* sql`INSERT INTO runs (id, task_id, kind, status, created_at, ended_at) VALUES
      ('r-idle', ${idle}, 'prompt', 'exited', ${epoch}, '1970-01-01T00:05:00.000Z'),
      ('r-stale', ${stale}, 'prompt', 'exited', ${epoch}, ${epoch})`.pipe(Effect.orDie)
    yield* TestClock.adjust("56 minutes")
    yield* compactIdle
    assert.deepStrictEqual([Option.getOrThrow(yield* repo.latest(idle)).kind, Option.getOrThrow(yield* repo.latest(stale)).kind], ["compact", "compact"])
    assert.include(yield* notices(idle), "Compacting the conversation after 50 minutes idle")
    const t = yield* task(idle)
    assert.deepStrictEqual([t.status, t.running], ["in_review", true])
  })

  boardTest("a settled task stays settled across a compact run's start and end, while a prompt run un-settles it (HE-160)", function* () {
    const [sql, id] = [yield* SqlClient.SqlClient, yield* newTask({ status: "in_review", running: false })]
    const settledAt = Timestamp.make("2026-12-10T01:00:00.000Z")
    yield* sql`UPDATE tasks SET settled_at = ${settledAt} WHERE id = ${id}`.pipe(Effect.orDie)

    const started = yield* send(id, "/compact")
    const compactRun = Option.getOrThrow(yield* (yield* RunRepo).latest(id))
    assert.deepStrictEqual([started.running, started.settled_at, compactRun.kind], [true, settledAt, "compact"])
    yield* (yield* RunEnds).ended({ _tag: "RunExited", run: compactRun.id, task: id, exit: OK, errorTail: "" })
    const afterCompact = yield* task(id)
    assert.deepStrictEqual([afterCompact.running, afterCompact.status, afterCompact.settled_at], [false, "in_review", settledAt])

    const promptTask = yield* running({ task: yield* newTask({ status: "in_progress" }) })
    yield* sql`UPDATE tasks SET settled_at = ${settledAt} WHERE id = ${promptTask.task}`.pipe(Effect.orDie)
    yield* output(promptTask.agent, [result("success")])
    yield* ended(promptTask.agent)
    const afterPrompt = yield* task(promptTask.task)
    assert.deepStrictEqual([afterPrompt.running, afterPrompt.status, afterPrompt.settled_at], [false, "in_review", null])
  })
})
