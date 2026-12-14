import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, FileSystem } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import type { TaskId } from "@huntaway/contracts"
import type { FakeAgent } from "@huntaway/testing"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { RunDir } from "./RunDir.ts"
import { RunInput, STEER_GRACE, STOP_GRACE } from "./RunInput.ts"
import { RunOutput } from "./RunOutput.ts"
import { RunRepo } from "./RunRepo.ts"
import { Runs } from "./Runs.ts"
import type { SendRefused } from "./Runs.ts"
import * as H from "./tests/helpers.ts"

const {
  AT,
  boardTest,
  claudeReplay: replay,
  claudeResult: result,
  claudeSaid: said,
  getTask: task,
  items,
  newTask,
  notices,
  only,
  output,
  results,
  runningAgent: running,
  send,
  some,
  userMessages,
} = H

const refusal = <A, R>(effect: Effect.Effect<A, SendRefused | { readonly _tag: "TaskNotFound" }, R>) =>
  Effect.flip(effect).pipe(Effect.map((e) => (e._tag === "SendRefused" ? e : assert.fail(`expected SendRefused, got ${e._tag}`))))
const userLines = (agent: FakeAgent) =>
  Effect.map(agent.input, (lines) => lines.filter((l) => typeof l === "object" && l !== null && "type" in l && l.type === "user"))
const userLine = (uuid: string | undefined, content: string) => ({ type: "user", uuid, message: { role: "user", content } })

describe("Runs.send", () => {
  boardTest("steers a message into the running turn; it enters the thread when the agent takes it in", function* () {
    const { task: id, agent } = yield* running()
    let t = yield* send(id, "  also do this  ")
    const steer = only(t.steering)
    assert.deepStrictEqual(
      [t.queued_message, steer.written, yield* agent.input, yield* userMessages(id)],
      [null, true, [userLine(steer.id, "also do this")], []],
    )

    yield* output(agent, [replay("the prompt's id", "the prompt"), replay(steer.id, "also do this")])
    assert.deepStrictEqual(
      [yield* userMessages(id), (yield* task(id)).steering, yield* agent.inputClosed],
      [[{ text: "also do this", steered: true }], [], false],
    )

    yield* output(agent, [result("success", 0.5)])
    assert.isTrue(yield* agent.inputClosed)
    t = yield* send(id, "too late")
    assert.deepStrictEqual([t.queued_message, t.steering.length], ["too late", 0])
  })

  boardTest("a message that misses the turn starts the next; each turn's result shows its own cost", function* () {
    const { task: id, agent } = yield* running()
    const steer = only((yield* send(id, "one more thing")).steering)
    yield* output(agent, [result("success", 0.1)])
    assert.isFalse(yield* agent.inputClosed)
    yield* output(agent, [replay(steer.id, "one more thing"), result("success", 0.25)])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* userMessages(id)).length], [true, 1])
    const costs = (yield* results(id)).map((r) => {
      const m: unknown = r.metadata
      return typeof m === "object" && m !== null && "total_cost_usd" in m ? m.total_cost_usd : null
    })
    assert.strictEqual(costs.length, 2)
    assert.closeTo(typeof costs[1] === "number" ? costs[1] : 0, 0.15, 1e-9)
    assert.closeTo((yield* task(id)).cost_usd, 0.25, 1e-9)
  })

  boardTest("messages waiting at a turn's end get STEER_GRACE to start the next turn, then the input is closed", function* () {
    const { task: id, agent } = yield* running()
    yield* send(id, "one more thing")
    yield* output(agent, [result("success", 0.1)])
    yield* TestClock.adjust("29 seconds")
    assert.isFalse(yield* agent.inputClosed)
    yield* TestClock.adjust("1 second")
    yield* (yield* RunInput).settled(agent.run.id, "steer")
    assert.deepStrictEqual([yield* agent.inputClosed, STEER_GRACE], [true, "30 seconds"])
  })

  boardTest("a message queued for after the turn waits for its end, then starts the next turn of the same run (HE-113)", function* () {
    const { task: id, agent } = yield* running()
    let t = yield* send(id, "and then this", { queue: true })
    assert.deepStrictEqual([t.queued_message, t.steering.length, yield* agent.input], ["and then this", 0, []])
    yield* output(agent, [result("success", 0.1)])
    t = yield* task(id)
    const steer = only(t.steering)
    assert.deepStrictEqual(
      [t.queued_message, steer.written, yield* agent.inputClosed, yield* userLines(agent)],
      [null, true, false, [userLine(steer.id, "and then this")]],
    )
    yield* output(agent, [replay(steer.id, "and then this"), result("success", 0.2)])
    assert.deepStrictEqual([yield* userMessages(id), yield* agent.inputClosed], [[{ text: "and then this", steered: true }], true])
  })

  boardTest("what is queued stays for the next run when the turn failed; a /compact keeps what follows it (HE-113)", function* () {
    const { task: id, agent } = yield* running()
    yield* send(id, "and then this", { queue: true })
    yield* output(agent, [result("error_during_execution", 0.1)])
    const t = yield* task(id)
    assert.deepStrictEqual([t.queued_message, t.steering.length, yield* agent.inputClosed], ["and then this", 0, true])

    const second = yield* running()
    yield* send(second.task, "first", { queue: true })
    yield* send(second.task, "/compact")
    yield* send(second.task, "then", { queue: true })
    yield* output(second.agent, [result("success", 0.1)])
    const u = yield* task(second.task)
    assert.deepStrictEqual([u.queued_message, u.steering.map((s) => s.text)], ["/compact\n\nthen", ["first"]])
    assert.deepStrictEqual(yield* userLines(second.agent), [userLine(u.steering[0]?.id, "first")])
  })

  boardTest("as a run ends, a queued /compact goes alone, and the messages around it in runs of their own (HE-113)", function* () {
    const [runs, repo, queue] = [yield* Runs, yield* RunRepo, yield* TaskRepo]
    const next = Effect.fnUntraced(function* (id: TaskId) {
      yield* repo.setPhase(some(yield* repo.latest(id)).id, "exited")
      const after = yield* runs.sendQueued(id)
      return [some(yield* repo.latest(id)).kind, after.queued_message] as const
    })
    const enqueueAll = (id: TaskId, texts: ReadonlyArray<string>) =>
      Effect.forEach(texts, (text) => queue.enqueue(id, { text, source: "user", automation_run_id: null }, AT), { concurrency: 1, discard: true })

    const a = (yield* running()).task
    yield* enqueueAll(a, ["and then this", "/compact"])
    assert.deepStrictEqual([yield* next(a), yield* userMessages(a)], [["prompt", "/compact"], [{ text: "and then this", steered: false }]])
    const b = (yield* running()).task
    yield* enqueueAll(b, ["/compact", "A"])
    assert.deepStrictEqual(yield* next(b), ["compact", "A"])
  })

  boardTest("a blank Start left queued is sent nothing at the turn's end, and doesn't hold a /plan behind it (HE-113)", function* () {
    const [runs, queue] = [yield* Runs, yield* TaskRepo]
    const blank = { text: "", source: "user", automation_run_id: null } as const
    const { task: id, agent } = yield* running()
    yield* queue.enqueue(id, blank, AT)
    yield* output(agent, [result("success", 0.1)])
    assert.deepStrictEqual([yield* userLines(agent), (yield* task(id)).steering, yield* agent.inputClosed], [[], [], true])

    const waiting = yield* newTask({ status: "todo" })
    yield* queue.enqueue(waiting, blank, AT)
    yield* queue.enqueue(waiting, { text: "/plan do it", source: "user", automation_run_id: null }, AT)
    const t = yield* runs.sendQueued(waiting)
    assert.deepStrictEqual([t.running, t.queued_message], [true, null])
  })

  boardTest("queues for runs that can't take messages: an older build's, and /compact", function* () {
    const older = yield* send((yield* running({ input: false })).task, "later")
    assert.deepStrictEqual([older.queued_message, older.steering.length], ["later", 0])
    const { task: id, agent } = yield* running()
    const t = yield* send(id, "/compact")
    assert.deepStrictEqual([t.queued_message, t.steering.length, yield* agent.input], ["/compact", 0, []])
  })

  boardTest("messages sent while a run is prepared go once its agent starts", function* () {
    const { task: id, agent } = yield* running({ input: false })
    yield* (yield* RunRepo).setPhase(agent.run.id, "preparing")
    let t = yield* send(id, "early")
    assert.isFalse(t.steering[0]?.written ?? true)
    yield* (yield* RunDir).createInput(agent.run.id)
    assert.isTrue(yield* (yield* RunInput).writeSteers(id))
    t = yield* task(id)
    assert.deepStrictEqual([t.steering[0]?.written ?? false, yield* agent.input], [true, [userLine(t.steering[0]?.id, "early")]])
  })

  boardTest("/plan gives the task the plan label, and waits for a run that can write the plan", function* () {
    const { task: id, agent } = yield* running()
    const t = yield* send(id, "/plan  the cache ")
    assert.deepStrictEqual([t.labels, t.queued_message, t.steering.length, yield* agent.input], [["plan"], "/plan  the cache", 0, []])
    assert.strictEqual((yield* send(id, "and this")).steering.length, 1)
    const other = yield* running()
    yield* send(other.task, "/planner go")
    assert.deepStrictEqual(
      (yield* other.agent.input).map((l) => (typeof l === "object" && l !== null && "message" in l ? l.message : null)),
      [{ role: "user", content: "/planner go" }],
    )
    assert.deepStrictEqual((yield* task(other.task)).labels, [])
  })

  boardTest("another agent's message leaves the question to the user and finish_work; the user's answers it", function* () {
    const { task: id, agent } = yield* running()
    yield* (yield* RunRepo).update(agent.run.id, { attention: "Which one?", finished: true })
    const fromAgent = only((yield* send(id, "from another task", { source: "agent" })).steering)
    assert.isTrue(fromAgent.from_agent)
    yield* output(agent, [replay(fromAgent.id, "from another task")])
    let row = yield* agent.row
    assert.deepStrictEqual([row.attention, row.finished], ["Which one?", true])
    const mine = only((yield* send(id, "the second")).steering)
    yield* output(agent, [replay(mine.id, "the second")])
    row = yield* agent.row
    assert.deepStrictEqual([row.attention, row.finished], [null, false])
  })

  boardTest("an archived project's agents don't start, and its messages aren't queued where nothing would send them", function* () {
    const id = yield* newTask({ project: yield* H.insertProject({ archived: true }), status: "todo" })
    const failed = yield* refusal(send(id, "Go"))
    assert.strictEqual(failed.reason, "archived")
    assert.include(failed.detail, "is archived")
    const t = yield* task(id)
    assert.deepStrictEqual([t.status, t.waiting, t.queued_message, t.running], ["todo", false, null, false])
  })

  boardTest("a message to a task waiting for its usage limit's reset joins the queue, and it carries on once the limit resets", function* () {
    const id = yield* newTask({ status: "in_progress" })
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET waiting = 1, limit_reset_at = '1970-01-01T01:00:00.000Z' WHERE id = ${id}`.pipe(Effect.orDie)
    const t = yield* send(id, "Carry on")
    assert.deepStrictEqual(
      [t.waiting, t.running, t.queued_message, t.limit_reset_at, yield* (yield* Runs).isRunning(id)],
      [true, false, "Carry on", "1970-01-01T01:00:00.000Z", false],
    )
    yield* TestClock.adjust("62 minutes")
    yield* (yield* Runs).startUnblocked(null)
    const after = yield* task(id)
    assert.deepStrictEqual([after.waiting, after.running, after.queued_message, after.limit_reset_at], [false, true, null, null])
    assert.include(yield* notices(id), "Its usage limit has reset, so its agent is carrying on")
  })

  boardTest("Carry on then: a task out of usage waits for the reset; not one that isn't, or is running", function* () {
    const [runs, sql, id] = [yield* Runs, yield* SqlClient.SqlClient, yield* newTask({ status: "needs_attention" })]
    yield* sql`UPDATE tasks SET limit_reset_at = '1970-01-01T01:00:00.000Z' WHERE id = ${id}`.pipe(Effect.orDie)
    const t = yield* runs.waitForReset(id)
    assert.deepStrictEqual([t.waiting, t.status, t.attention_reason], [true, "in_progress", null])
    assert.strictEqual((yield* Effect.flip(runs.waitForReset(yield* newTask({ status: "needs_attention" }))))._tag, "WaitRefused")
  })

  boardTest("a task created to start starts at once", function* () {
    const [runs, id, quiet] = [yield* Runs, yield* newTask({ status: "todo" }), yield* newTask({ status: "todo" })]
    assert.isTrue((yield* runs.created(yield* task(id), { title: "Go", start: "now please" })).running)
    assert.deepStrictEqual(yield* userMessages(id), [{ text: "now please", steered: false }])
    assert.isFalse((yield* runs.created(yield* task(quiet), { title: "Later" })).running)
  })

  boardTest("a message to a task whose dependencies aren't merged waits for them, queued", function* () {
    const pr = yield* H.insertProject()
    const [dep, id] = [yield* newTask({ project: pr, status: "todo" }), yield* newTask({ project: pr, status: "todo" })]
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET depends_on = ${`["${dep}"]`} WHERE id = ${id}`.pipe(Effect.orDie)
    const t = yield* send(id, "Do the thing")
    assert.deepStrictEqual([t.waiting, t.status, t.queued_message, t.running], [true, "in_progress", "Do the thing", false])
    assert.deepStrictEqual([yield* notices(id), yield* (yield* Runs).isRunning(id)], [["Queued until OLD-1 is merged"], false])
  })

  it.effect("a queued message stays when its run can't start: no agents on this host, or its registration fails", () =>
    Effect.gen(function* () {
      yield* H.runBoard(
        Effect.gen(function* () {
          const [id, repo] = [yield* newTask({ status: "todo" }), yield* TaskRepo]
          yield* repo.enqueue(id, { text: "First", source: "agent", automation_run_id: null }, AT)
          assert.strictEqual((yield* refusal(send(id, "Second"))).reason, "no_agents")
          assert.deepStrictEqual(yield* repo.queued(id), [{ text: "First", source: "agent", automation_run_id: null, hops: 0 }])
        }),
        { noAgents: true },
      )
      yield* H.runBoard(
        Effect.gen(function* () {
          const [id, repo, sql] = [yield* newTask({ status: "todo" }), yield* TaskRepo, yield* SqlClient.SqlClient]
          yield* repo.enqueue(id, { text: "queued", source: "user", automation_run_id: null }, AT)
          yield* sql`CREATE TRIGGER no_start BEFORE UPDATE OF running ON tasks WHEN NEW.running = 1 BEGIN SELECT RAISE(ABORT, 'disk full'); END`.pipe(
            Effect.orDie,
          )
          assert.isTrue(Exit.isFailure(yield* Effect.exit(send(id, "go"))))
          const t = yield* task(id)
          assert.deepStrictEqual([yield* (yield* Runs).isRunning(id), t.running, t.queued_message, yield* userMessages(id)], [false, false, "queued", []])
        }),
      )
    }),
  )

  boardTest("takes back what is queued, giving the task as it was", function* () {
    const { task: id } = yield* running({ input: false })
    yield* send(id, "later")
    assert.deepStrictEqual([(yield* (yield* Runs).dropQueued(id)).queued_message, (yield* task(id)).queued_message], ["later", null])
  })

  boardTest("/new starts a new conversation, refused while the agent runs", function* () {
    assert.strictEqual((yield* refusal(send((yield* running()).task, "/new"))).reason, "agent_running")
    const idle = yield* newTask({ status: "in_review", session: "s9" })
    const t = yield* send(idle, "/new")
    assert.deepStrictEqual([t.session_id, t.running, yield* notices(idle)], [null, false, ["The next message starts a new conversation with the agent"]])
  })

  boardTest("/output-style sets the task's style, tells a running agent, and names the styles its agent listed", function* () {
    const { task: id, agent } = yield* running()
    yield* output(agent, [
      {
        type: "control_response",
        response: {
          subtype: "success",
          request_id: `huntaway-init-${agent.run.id}`,
          response: { output_style: "default", available_output_styles: ["default", "Explanatory", "Terse"] },
        },
      },
    ])
    yield* send(id, "/output-style")
    yield* send(id, "/output-style Nope")
    assert.strictEqual((yield* task(id)).output_style, null)
    const t = yield* send(id, "/output-style explanatory")
    assert.deepStrictEqual([t.output_style, t.running, yield* userMessages(id)], ["Explanatory", true, []])
    assert.deepStrictEqual(
      (yield* items(id)).flatMap((i) => (i.type === "notice" ? [`${i.level}: ${i.text}`] : [])),
      ["info: Output style: default", "warning: No output style is called Nope", "info: Output style: Explanatory"],
    )
    assert.deepInclude(only(yield* agent.input), {
      type: "control_request",
      request: { subtype: "apply_flag_settings", settings: { outputStyle: "Explanatory" } },
    })
    const after = yield* send(id, "/output-style Terse\n\nAttached files:\n- a.png")
    assert.deepStrictEqual([after.output_style, after.steering.map((st) => st.text)], ["Terse", ["Attached files:\n- a.png"]])
  })

  boardTest("/output-style on an idle task starts no run, and takes a style no run has listed yet as it is named", function* () {
    const t = yield* send(yield* newTask({ status: "in_review", session: "s9" }), "/output-style my-plugin:Pirate")
    assert.deepStrictEqual([t.output_style, t.running, t.status], ["my-plugin:Pirate", false, "in_review"])
  })

  boardTest("a task with no style of its own is launched with its profile's, which /output-style names (HE-111)", function* () {
    const [runs, repo, dir, sql, id] = [yield* Runs, yield* RunRepo, yield* RunDir, yield* SqlClient.SqlClient, yield* newTask({ status: "todo" })]
    yield* sql`UPDATE profiles SET default_output_style = 'Concise' WHERE id = 'p'`.pipe(Effect.orDie)
    yield* send(id, "/output-style")
    assert.deepStrictEqual(yield* notices(id), ["Output style: Concise (the profile's)"])
    yield* send(id, "hello")
    yield* runs.launched(id)
    const spec = yield* dir.spec(some(yield* repo.latest(id)).id)
    assert.include(spec?.args[spec.args.indexOf("--settings") + 1] ?? "", '"outputStyle":"Concise"')
  })
})

describe("starting a run", () => {
  boardTest("registers the run with its message, the task running, and launches it: a launch that fails leaves no agent behind", function* () {
    const [runs, repo, dir, fs, id] = [yield* Runs, yield* RunRepo, yield* RunDir, yield* FileSystem.FileSystem, yield* newTask({ status: "todo" })]
    const t = yield* send(id, "hello")
    assert.deepStrictEqual([t.running, t.steerable, t.status, t.run_started_at !== null], [true, true, "in_progress", true])
    assert.deepStrictEqual(yield* userMessages(id), [{ text: "hello", steered: false }])
    const started = some(yield* repo.latest(id))
    assert.isTrue(started.kind === "prompt" && started.write_no !== null)
    yield* runs.launched(id)
    const spec = yield* dir.spec(started.id)
    assert.isTrue(spec !== null && spec.args.includes("--input-format") && spec.args.at(-2) === "--mcp-config")
    const tmp = spec?.args.findLast((_, i) => spec.args[i - 1] === "--add-dir")
    assert.isTrue(tmp !== undefined && tmp.includes("task-tmp"), tmp)
    assert.deepStrictEqual([yield* dir.inputClosed(started.id), yield* dir.marker(started.id, "reap")], [true, true])
    const [init, first] = (yield* fs.readFileString(`${dir.path(started.id)}/prompt`).pipe(Effect.orDie)).split("\n")
    assert.include(init ?? "", '"subtype":"initialize"')
    assert.include(first ?? "", "# S-1: A task")
    assert.include(first ?? "", "hello")
  })

  boardTest("a stop while the run is prepared gives its launch up", function* () {
    const [runs, repo, id] = [yield* Runs, yield* RunRepo, yield* newTask({ status: "todo" })]
    yield* send(id, "hello")
    assert.deepStrictEqual(yield* runs.stop(id), { stopped: true })
    yield* runs.launched(id)
    const stopped = yield* repo.latest(id)
    assert.isTrue(stopped._tag === "Some" && stopped.value.stop === "requested" && stopped.value.phase === "preparing")
  })

  boardTest("/compact starts a compaction, which doesn't move the card; with no conversation there's nothing to compact", function* () {
    const [repo, dir, id] = [yield* RunRepo, yield* RunDir, yield* newTask({ status: "in_review", session: "s1" })]
    const t = yield* send(id, "/compact keep the notes")
    const started = some(yield* repo.latest(id))
    assert.deepStrictEqual([t.status, t.running, t.steerable, started.kind], ["in_review", true, false, "compact"])
    yield* (yield* Runs).launched(id)
    assert.isFalse((yield* dir.spec(started.id))?.args.includes("--input-format") ?? true)
    assert.strictEqual((yield* refusal(send(yield* newTask({ status: "todo" }), "/compact"))).reason, "no_conversation")
  })
})

describe("Runs.stop", () => {
  boardTest("interrupts the turn; the turn it cuts short is marked interrupted and closes the input", function* () {
    const [{ task: id, agent }, runs] = [yield* running(), yield* Runs]
    assert.deepStrictEqual(yield* runs.stop(id), { stopped: true })
    const sent = yield* agent.input
    assert.isTrue(sent.length === 1 && typeof sent[0] === "object" && sent[0] !== null && "type" in sent[0] && sent[0].type === "control_request")
    assert.isFalse(yield* agent.inputClosed)
    yield* output(agent, [result("error_during_execution", 0)])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* agent.row).stop], [true, "interrupted"])
    const last = (yield* results(id)).at(-1)
    assert.isTrue(last?.type === "turn_result" && last.interrupted === true)
    assert.deepStrictEqual(yield* runs.stop(yield* newTask()), { stopped: false })
  })

  boardTest("a message waiting when stopped starts the next turn, which is no longer stopped", function* () {
    const { task: id, agent } = yield* running()
    const steer = only((yield* send(id, "do this instead")).steering)
    yield* (yield* RunRepo).update(agent.run.id, { attention: "a question" })
    yield* (yield* Runs).stop(id)
    yield* output(agent, [result("error_during_execution", 0)])
    assert.isFalse(yield* agent.inputClosed)
    yield* output(agent, [replay(steer.id, "do this instead")])
    const row = yield* agent.row
    assert.deepStrictEqual([row.stop, row.attention], ["none", null])
    yield* output(agent, [result("success", 0)])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* agent.row).result_error], [true, null])
  })

  boardTest("a message taken in before a stop doesn't undo it", function* () {
    const { task: id, agent } = yield* running()
    const steer = only((yield* send(id, "and this")).steering)
    yield* (yield* Runs).stop(id)
    yield* output(agent, [replay(steer.id, "and this"), result("error_during_execution", 0)])
    assert.notStrictEqual((yield* agent.row).stop, "none")
    assert.isTrue(yield* agent.inputClosed)
  })

  boardTest("an earlier stop's grace doesn't cut a later one short; an agent that doesn't end its turn is stopped", function* () {
    const [{ task: id, agent }, runs] = [yield* running(), yield* Runs]
    const steer = only((yield* send(id, "do this instead")).steering)
    yield* runs.stop(id)
    yield* output(agent, [result("error_during_execution", 0), replay(steer.id, "do this instead")])
    yield* TestClock.adjust("5 seconds")
    yield* runs.stop(id)
    yield* TestClock.adjust("7500 millis")
    assert.isFalse(yield* agent.inputClosed)
    yield* TestClock.adjust("5 seconds")
    yield* (yield* RunInput).settled(agent.run.id, "stop")
    assert.deepStrictEqual([yield* agent.inputClosed, STOP_GRACE], [true, "10 seconds"])
  })

  boardTest("a send racing with turnEnded either keeps input open for the steer or queues the message", function* () {
    const input = yield* RunInput
    for (let i = 0; i < 10; i++) {
      const { task: id, agent } = yield* running()
      const row = yield* agent.row
      yield* Effect.all(i % 2 === 0 ? [send(id, "right at turn end"), input.turnEnded(row)] : [input.turnEnded(row), send(id, "right at turn end")], {
        concurrency: "unbounded",
      })
      const [t, closed] = [yield* task(id), yield* agent.inputClosed]
      if (closed) assert.deepStrictEqual([t.steering.length, t.queued_message], [0, "right at turn end"])
      else assert.deepStrictEqual([t.steering.length, t.queued_message], [1, null])
    }
  })
})

describe("a Claude run's output", () => {
  boardTest("records the agent's reply, the session and the turn's end", function* () {
    const { task: id, agent } = yield* running({ task: yield* newTask({ running: true }) })
    yield* output(agent, [
      { type: "system", subtype: "init", session_id: "s7" },
      said("Done it."),
      result("success", 0.3, { session_id: "s7", result: "Done it." }),
    ])
    const [t, row, fs] = [yield* task(id), yield* agent.row, yield* FileSystem.FileSystem]
    assert.strictEqual(t.session_id, "s7")
    assert.closeTo(t.cost_usd, 0.3, 1e-9)
    assert.deepStrictEqual([row.session_id, row.saw_result, row.between_turns, row.result_error], ["s7", true, true, null])
    assert.deepStrictEqual(
      (yield* items(id)).map((i) => i.type),
      ["assistant_message", "turn_result"],
    )
    assert.deepStrictEqual([row.out_offset, yield* agent.inputClosed], [Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size), true])
  })

  boardTest("a line read again (the server stopped before more was saved) adds nothing twice", function* () {
    const { task: id, agent } = yield* running()
    yield* output(agent, [said("Once.")])
    const row = yield* agent.row
    yield* (yield* RunOutput).handle(row, yield* H.encodeJson(said("Once.")), row.out_offset)
    const texts = (yield* items(id)).flatMap((i) => (i.type === "assistant_message" ? [i.text] : []))
    assert.isAtMost(texts.length, 2)
    assert.strictEqual(texts[0], "Once.")
  })

  boardTest("a resumed session's leftover background task doesn't end the run (HA-404); a later one does", function* () {
    const { task: id, agent } = yield* running()
    const leftover = { ...result("success", 0.1), num_turns: 0, duration_api_ms: 0, result: "", origin: { kind: "task-notification" } }
    yield* output(agent, [{ type: "system", subtype: "init", session_id: "s1" }, leftover])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* results(id)).length], [false, 0])
    yield* output(agent, [{ type: "system", subtype: "init", session_id: "s1" }, replay("the prompt's id", "the prompt"), result("success", 0.2)])
    assert.isTrue(yield* agent.inputClosed)
  })

  boardTest("results before the prompt is taken in are other turns' (HA-405); one naming it ends its turn", function* () {
    const [{ task: id, agent }, dir] = [yield* running(), yield* RunDir]
    yield* dir.setAwaited(agent.run.id, "p1")
    yield* output(agent, [
      { ...result("success", 0.1), num_turns: 3, origin: { kind: "task-notification" } },
      { ...result("success", 0.1), num_turns: 2, origin: { kind: "peer", from: "a1" } },
      { ...result("success", 0.1), user_message_uuids: ["someone else's"] },
    ])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* results(id)).length, (yield* agent.row).saw_result], [false, 0, false])
    yield* output(agent, [{ type: "system", subtype: "init", session_id: "s1", user_message_uuids: ["p1"] }])
    assert.strictEqual(yield* dir.awaited(agent.run.id), null)
    yield* output(agent, [{ ...result("success", 0.2), user_message_uuids: ["p1"] }])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* results(id)).length], [true, 1])
  })

  boardTest("a result that names the prompt ends its turn; so does the replayed prompt, and a result naming no turn", function* () {
    const dir = yield* RunDir
    const awaited = (lines: ReadonlyArray<unknown>) =>
      Effect.gen(function* () {
        const { agent } = yield* running()
        yield* dir.setAwaited(agent.run.id, "p1")
        yield* output(agent, lines)
        return agent
      })
    assert.isTrue(yield* (yield* awaited([{ ...result("success", 0.2), user_message_uuids: ["p1", "s2"] }])).inputClosed)
    const replayed = yield* (yield* awaited([replay("p1", "the prompt"), { ...result("success", 0.2), origin: { kind: "task-notification" } }])).row
    assert.deepStrictEqual([replayed.saw_result, replayed.between_turns], [true, true])
    const errored = yield* awaited([{ type: "result", subtype: "error_during_execution", is_error: true, num_turns: 0, total_cost_usd: 0 }])
    assert.deepStrictEqual([yield* errored.inputClosed, (yield* errored.row).result_error], [true, 'run ended with "error_during_execution"'])
  })

  boardTest("a session the model never answered is not resumed; a review thread's is kept", function* () {
    const notLoggedIn = { ...result("success", 0), is_error: true, result: "Not logged in", duration_api_ms: 0, session_id: "fresh" }
    const init = { type: "system", subtype: "init", session_id: "fresh" }
    const { task: id, agent } = yield* running({ task: yield* newTask({ running: true }) })
    yield* output(agent, [init, notLoggedIn])
    assert.strictEqual((yield* task(id)).session_id, null)
    const review = yield* newTask({ running: true })
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET kind = 'review' WHERE id = ${review}`.pipe(Effect.orDie)
    yield* output((yield* running({ task: review })).agent, [init, notLoggedIn])
    assert.strictEqual((yield* task(review)).session_id, "fresh")
  })

  boardTest("a turn's end closes the input even if it can't be recorded", function* () {
    const { agent } = yield* running()
    yield* (yield* SqlClient.SqlClient)`CREATE TRIGGER no_end BEFORE UPDATE OF saw_result ON runs BEGIN SELECT RAISE(ABORT, 'disk full'); END`.pipe(
      Effect.orDie,
    )
    yield* output(agent, [result("success", 0.1)])
    assert.isTrue((yield* agent.inputClosed) && (yield* agent.row).out_offset > 0)
  })

  boardTest("a request nobody answers is refused at once, so the agent isn't left waiting", function* () {
    const { agent } = yield* running()
    yield* output(agent, [
      { type: "control_request", request_id: "r1", request: { subtype: "elicitation" } },
      { type: "control_request", request_id: "r2", request: { subtype: "hook_callback" } },
    ])
    assert.deepStrictEqual(yield* agent.input, [
      { type: "control_response", response: { subtype: "error", request_id: "r1", error: 'the board doesn\'t handle "elicitation" requests' } },
      { type: "control_response", response: { subtype: "error", request_id: "r2", error: 'the board doesn\'t handle "hook_callback" requests' } },
    ])
  })

  boardTest("Claude Code refusing the board's tools is said in the thread", function* () {
    const { task: id, agent } = yield* running()
    yield* output(agent, [{ type: "control_response", response: { subtype: "error", request_id: `huntaway-init-${agent.run.id}`, error: "unsupported" } }])
    assert.deepStrictEqual(yield* notices(id), ["Claude Code didn't take the board's tools (unsupported), so this run goes on without them."])
  })
})
