import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import type { Profile, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import { Automations } from "../automations/Automations.ts"
import { Routines } from "../automations/Routines.ts"
import { atNow, boardLayer, lastRun, nz, profile, runsOf, sqlRun, tick } from "../automations/tests/board.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { isoOf } from "../automations/schedule.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { Assistant } from "./Assistant.ts"
import { Brief } from "./Brief.ts"
import { NAME, PRECHECK } from "./checkInText.ts"
import { die, eq, inc, is, noInc, tag } from "./tests/helpers.ts"

const on = die(Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["check_ins"] })))
const assistantOf = (p: Profile) => die(Effect.flatMap(Assistant, (a) => a.get(p.id)))

const answer = (thread: Task, text: string) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent({ task: thread.id })
    yield* TestClock.adjust("10 seconds")
    yield* (yield* Runs).launched(thread.id)
    yield* die((yield* Threads).appendFromAgent(thread.id, [{ type: "item.added", item: { id: `m-${thread.id}`, type: "assistant_message", text } }]))
    yield* (yield* RunRepo).update(agent.run.id, { saw_result: true })
    yield* sqlRun((sql) => sql`UPDATE tasks SET running = 0 WHERE id = ${thread.id}`)
    yield* (yield* Routines).runEnded({ _tag: "RunExited", run: agent.run.id, task: thread.id, exit: { code: 0, signal: null }, errorTail: "" })
  })

const decodeReport = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown)))
const reports = (assistant: TaskId) =>
  Effect.gen(function* () {
    const rows = yield* die(
      (yield* SqlClient.SqlClient)<{ readonly data: string }>`SELECT json_extract(data, '$.metadata') AS data FROM thread_items
        WHERE task_id = ${assistant} AND type = 'notice' AND json_extract(data, '$.code') = 'routine_report' ORDER BY pos`,
    )
    return yield* Effect.forEach(rows, (r) => die(decodeReport(r.data)), { concurrency: 1 })
  })

const at = (local: string) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(nz(local))
    yield* tick(nz(local))
    yield* (yield* Automations).idle
  })

type Env = Layer.Success<ReturnType<typeof boardLayer>> | Scope.Scope
const test = <A>(
  name: string,
  f: (ctx: { readonly brief: Effect.Success<typeof Brief>; readonly p: Profile }) => Generator<Effect.Effect<unknown, Error, Env>, A, never>,
) =>
  it.effect(name, () =>
    atNow(
      Effect.flatMap(Effect.all({ brief: Brief, p: profile("personal") }, { concurrency: 1 }), (ctx) => Effect.gen(() => f(ctx))).pipe(
        Effect.scoped,
        Effect.provide(boardLayer()),
      ),
    ),
  )

describe("check-ins", () => {
  test("the template is refused while the experiment is off, and makes a weekday routine at each time", function* ({ brief, p }) {
    is(yield* tag(brief.addCheckIn(p.id, null, null, false)), "Invalid")
    yield* on
    const a = yield* brief.addCheckIn(p.id, ["16:30", "9:00", "16:30"], ["fri", "mon"], false)
    eq([a.name, a.enabled, a.project_id, a.precheck], [NAME, true, null, PRECHECK])
    eq([a.trigger, a.next_run_at], [{ kind: "daily", time: "09:00, 16:30", weekdays: ["mon", "fri"] }, isoOf(nz("2026-10-02 09:00"))])
    const message = a.action.kind === "message_assistant" ? a.action.message : ""
    inc(message, "{{last_run}}", "{{quiet_runs}}", "list_tasks", "needs_attention", "in_review", "list_tracked_work", "list_automations", "NO_REPLY")
    noInc(message, "{{google}}")
    const withGoogle = yield* brief.addCheckIn(p.id, null, null, true)
    inc(withGoogle.action.kind === "message_assistant" ? withGoogle.action.message : "", "{{google}}")
    eq(withGoogle.trigger, { kind: "daily", time: "11:00, 16:30", weekdays: ["mon", "tue", "wed", "thu", "fri"] })
    is(yield* tag(brief.addCheckIn(p.id, ["11:00", "25:00"], null, false)), "Invalid")
  })
  test("a check-in waits while the user's talking to the assistant, stays quiet with nothing to say, and reports what needs them", function* ({ brief, p }) {
    yield* on
    const a = yield* brief.addCheckIn(p.id, null, null, false)
    const assistant = yield* assistantOf(p)
    const threads = yield* Threads
    yield* TestClock.setTime(nz("2026-10-01 16:15"))
    yield* die(threads.userMessage(assistant.id, "What's on tomorrow?", {}))
    yield* TestClock.setTime(nz("2026-10-01 16:25"))
    yield* die(threads.userMessage(assistant.id, "From your routine", { routine: true }))
    yield* at("2026-10-01 16:30")
    let r = yield* lastRun(a)
    eq([r.status, r.task_id], ["skipped", null])
    is(r.detail, "Skipped: its precheck found nothing to do (exit 1): you messaged the assistant 15 min ago")
    yield* at("2026-10-02 11:00")
    r = yield* lastRun(a)
    is(r.status, "ok", r.detail ?? "")
    const quiet = (yield* (yield* TaskRepo).get(r.task_id ?? "")) ?? assert.fail("no thread")
    const first = (yield* (yield* ThreadReaders).lastUserMessage(quiet.id)) ?? assert.fail("no message")
    inc(first.text, "Last check-in: never. Quiet check-ins in a row before this one: 0.")
    yield* answer(quiet, "Nothing new since the last check-in.\n\nNO_REPLY")
    eq([(yield* lastRun(a)).outcome, yield* reports(assistant.id)], ["quiet", []])
    yield* at("2026-10-02 16:30")
    r = yield* lastRun(a)
    is(r.status, "ok", r.detail ?? "")
    const reported = (yield* (yield* TaskRepo).get(r.task_id ?? "")) ?? assert.fail("no thread")
    const second = (yield* (yield* ThreadReaders).lastUserMessage(reported.id)) ?? assert.fail("no message")
    inc(second.text, "Last check-in: 2026-10-02T11:00:00+13:00. Quiet check-ins in a row before this one: 1.")
    yield* answer(reported, "WEB-4 is ready to merge and waiting on you.")
    const posted = (yield* reports(assistant.id)).map((x) => [x["automation"], x["outcome"], x["text"]])
    eq(
      [(yield* lastRun(a)).outcome, posted, (yield* runsOf(a)).map((x) => x.status)],
      ["reported", [[NAME, "reported", "WEB-4 is ready to merge and waiting on you."]], ["skipped", "ok", "ok"]],
    )
  })
})
