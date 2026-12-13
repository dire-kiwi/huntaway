import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Fiber, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { NewAutomation, Profile, Task } from "@huntaway/contracts"
import { fakeAgent, tempDir } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { AutomationRepo } from "./AutomationRepo.ts"
import { Automations } from "./Automations.ts"
import { sortedJson } from "./delivery.ts"
import { KEEP_RUNS } from "./model.ts"
import { KEEP_THREAD_DAYS, Routines } from "./Routines.ts"
import { Scheduler } from "./Scheduler.ts"
import { dayStart, formatLocal, isoOf, parseTime } from "./schedule.ts"
import * as B from "./tests/board.ts"

type Env = Layer.Success<ReturnType<typeof B.boardLayer>> | Scope.Scope
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>, config: Partial<ServerConfigShape> = {}) =>
  it.effect(name, () => B.atNow(Effect.gen(f).pipe(Effect.scoped, Effect.provide(B.boardLayer(config)))))
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)

const AT = Timestamp.make("2026-10-01T00:00:00.000Z")
const EVERY_HOUR = { kind: "interval" as const, every_minutes: 60 }
const routine = (p: Profile, input: NewAutomation) => Effect.flatMap(Automations, (a) => a.create({ _tag: "Profile", id: p.id }, input))
const mkRoutine = (p: Profile, name: string, message = "x", opts: Partial<NewAutomation> & { readonly mode?: "thread" | "fresh" } = {}) => {
  const { mode, ...rest } = opts
  return routine(p, {
    name,
    trigger: EVERY_HOUR,
    action: mode === undefined ? { kind: "message_assistant", message } : { kind: "message_assistant", mode, message },
    ...rest,
  })
}
const writeFile = (path: string, text: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.writeFileString(path, text)).pipe(Effect.orDie)
const tickDue = (a: Parameters<typeof B.setNext>[0], at: number) => B.setNext(a, at - 1000).pipe(Effect.andThen(B.tick(at)))

const assistantOf = (p: Profile) =>
  Effect.gen(function* () {
    const id = TaskId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const dir = `${(yield* DataDir).root}/assistants/${id}`
    yield* (yield* FileSystem.FileSystem).makeDirectory(dir, { recursive: true }).pipe(Effect.orDie)
    yield* B.sqlRun(
      (sql) =>
        sql`INSERT INTO tasks (id, profile_id, title, status, task_type, number, work_dir, model, permission_mode, last_activity_at, created_at, updated_at) VALUES (${id}, ${p.id}, 'Assistant', 'todo', 'assistant', 1, ${dir}, 'opus', 'acceptEdits', ${AT}, ${AT}, ${AT})`,
    )
    return (yield* (yield* TaskRepo).get(id)) ?? assert.fail("no assistant")
  })
const withAssistant = (running = false, name = "personal") =>
  Effect.gen(function* () {
    const p = yield* B.profile(name)
    const assistant = yield* assistantOf(p)
    if (running) yield* fakeAgent({ task: assistant.id })
    return { p, assistant }
  })
const withWorkTask = Effect.gen(function* () {
  const web = yield* B.project(yield* B.profile("work"), "web", "WEB")
  yield* (yield* FileSystem.FileSystem).makeDirectory(web.repo_path, { recursive: true }).pipe(Effect.orDie)
  const t = yield* (yield* Tasks).create({ project_id: web.id, title: "Watch" }, Actor.user).pipe(Effect.orDie)
  yield* fakeAgent({ task: t.id })
  return { web, t }
})
const threadUnder = (assistant: Task, title: string) =>
  Effect.gen(function* () {
    const id = TaskId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const cols = { title, status: "in_progress" as const, task_type: "routine" as const, parent_id: assistant.id, work_dir: assistant.work_dir }
    yield* (yield* TaskRepo).insert(id, { family: "assistant", profile_id: assistant.profile_id, project_id: null, generateTitle: false, columns: cols }, AT)
    return (yield* (yield* TaskRepo).get(id)) ?? assert.fail("no thread")
  })
const said = (task: TaskId, text: string) =>
  Effect.flatMap(Threads, (t) =>
    t
      .userMessage(task, "go", {})
      .pipe(
        Effect.andThen(t.appendFromAgent(task, [{ type: "item.added", item: { id: `m-${text.length}-${task}`, type: "assistant_message", text } }])),
        Effect.orDie,
      ),
  )
const decodeReport = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown)))
const reports = (assistant: TaskId) =>
  Effect.flatMap(
    SqlClient.SqlClient,
    (sql) =>
      sql<{
        readonly data: string
      }>`SELECT json_extract(data, '$.metadata') AS data FROM thread_items WHERE task_id = ${assistant} AND type = 'notice' AND json_extract(data, '$.code') = 'routine_report' ORDER BY pos`,
  ).pipe(
    Effect.flatMap((rows) => Effect.forEach(rows, (r) => decodeReport(r.data), { concurrency: 1 })),
    Effect.orDie,
  )
const steered = (task: TaskId) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) =>
    sql<{
      readonly text: string
      readonly automation_run_id: string | null
    }>`SELECT text, automation_run_id FROM task_steers WHERE task_id = ${task} ORDER BY seq`.pipe(Effect.orDie),
  )
const routineThreads = Effect.flatMap(SqlClient.SqlClient, (sql) =>
  sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks WHERE task_type = 'routine'`.pipe(Effect.orDie),
).pipe(Effect.map((r) => r[0]?.n ?? 0))

describe("routines", () => {
  test("an at runs once however late, then turns itself off", function* () {
    const { p, assistant } = yield* withAssistant(true)
    const msg = "Remind them to call Sam."
    assert.include(yield* B.reason(mkRoutine(p, "Late", msg, { mode: "thread", trigger: { kind: "at", at: "2020-01-01 09:00" } })), "passed")
    let a = yield* mkRoutine(p, "Remind me", msg, { mode: "thread", trigger: { kind: "at", at: formatLocal(B.NZ, B.NOW + 2 * B.HOUR) } })
    const due = parseTime(a.next_run_at) ?? assert.fail("no next run")
    is(due, B.NOW + 2 * B.HOUR)
    assert.isTrue(a.trigger.kind === "at" && parseTime(a.trigger.at) === due)
    yield* B.tick(due + 3 * B.HOUR)
    yield* B.tick(due + 4 * B.HOUR)
    a = yield* B.get(a)
    const r = yield* B.runsOf(a)
    const [message] = yield* steered(assistant.id)
    eq([a.enabled, a.next_run_at, r.map((x) => `${x.status}:${x.task_id}`), message?.automation_run_id], [false, null, [`ok:${assistant.id}`], r[0]?.id])
    assert.isTrue(message?.text.startsWith('From your routine "Remind me", on its schedule:\n\nRemind them to call Sam.'), message?.text)
    yield* B.sqlRun((sql) => sql`UPDATE automations SET trigger = ${`{"at":"${isoOf(B.NOW - B.MINUTE)}","kind":"at"}`} WHERE id = ${a.id}`)
    assert.include(yield* B.reason(B.update(a.id, { enabled: true })), "passed")
  })

  test("a routine belongs to a profile and only messages its assistant", function* () {
    const p = yield* B.profile("work")
    const web = yield* B.project(p, "web", "WEB")
    const msg = { kind: "message_assistant" as const, message: "Check the mail" }
    assert.include(yield* B.reason(routine(p, { name: "x", trigger: EVERY_HOUR, action: { kind: "create_task", title: "x" } })), "only message the assistant")
    assert.include(yield* B.reason(B.create(web, { name: "x", trigger: EVERY_HOUR, action: msg })), "profile's routines")
    const a = yield* routine(p, { name: "x", trigger: EVERY_HOUR, action: msg })
    const automations = yield* Automations
    const listed = yield* automations.list({ _tag: "Profile", id: p.id })
    eq([a.project_id, a.profile_id, a.action], [null, p.id, { kind: "message_assistant", message: "Check the mail", mode: "fresh" }])
    eq(
      [listed.automations.map((x) => `${x.id}:${x.profile_id}:${x.cost_today_usd}`), (yield* automations.list({ _tag: "Project", id: web.id })).automations],
      [[`${a.id}:${p.id}:0`], []],
    )
    yield* B.reason(B.update(a.id, { action: { kind: "create_task", title: "x" } }))
    yield* B.sqlRun((sql) => sql`DELETE FROM profiles WHERE id = ${p.id}`)
    assert.isNull(yield* (yield* AutomationRepo).get(a.id))
  })

  test("a fresh run works in a thread of its own under the assistant", function* () {
    const { p, assistant } = yield* withAssistant()
    const a = yield* mkRoutine(p, "Inbox", "Anything new in the inbox?", { trigger: { kind: "cron", expr: "0 8 * * *" } })
    const r = yield* B.runNow(a.id)
    is(r.status, "ok", r.detail ?? "")
    const thread = (yield* (yield* TaskRepo).get(r.task_id ?? "")) ?? assert.fail("no thread")
    eq([thread.task_type, thread.parent_id, thread.project_id, thread.number, r.task?.key], ["routine", assistant.id, null, 2, "A-2"])
    eq([thread.work_dir, thread.model, thread.permission_mode], [assistant.work_dir, "opus", "acceptEdits"])
    assert.isTrue(thread.title.startsWith("Inbox · "), thread.title)
    const first = (yield* (yield* ThreadReaders).lastUserMessage(thread.id)) ?? assert.fail("no message")
    assert.isTrue(first.text.startsWith('This is a run of your routine "Inbox", by hand, from the board'), first.text)
    assert.include(first.text, "Anything new in the inbox?")
    assert.include(first.text, "NO_REPLY")
    assert.isTrue(first.routine)
    assert.isFalse((yield* (yield* Tasks).list({ _tag: "ByProfile", profile_id: p.id, include_assistant: true })).some((t) => t.id === thread.id))
  })

  test("HE-162: a fresh run starts on the profile's assistant config, with the model and effort for its agent", function* () {
    const { p, assistant } = yield* withAssistant(false, "harness")
    yield* (yield* TaskRepo).write(assistant.id, { session_id: "talking" }, AT)
    const [configs, profiles] = [yield* AgentConfigs, yield* Profiles]
    const [claude, codex] = [
      yield* configs.create({ name: "claude-162" }).pipe(Effect.orDie),
      yield* configs.create({ name: "codex-162", agent: "codex" }).pipe(Effect.orDie),
    ]
    yield* profiles.update(p.id, { claude_config_ids: [claude.id, codex.id], assistant_config_id: codex.id }).pipe(Effect.orDie)
    const threadOf = (name: string) =>
      Effect.gen(function* () {
        const r = yield* B.runNow((yield* mkRoutine(p, name, "Check", { trigger: { kind: "cron", expr: "0 8 * * *" } })).id)
        is(r.status, "ok", r.detail ?? "")
        const t = (yield* (yield* TaskRepo).get(r.task_id ?? "")) ?? assert.fail("no thread")
        return [t.claude_config_id, t.model, t.effort] as const
      })
    eq(yield* threadOf("Codex"), [codex.id, null, null])
    yield* profiles.update(p.id, { assistant_model: "gpt-6.1-sol", assistant_effort: "low" }).pipe(Effect.orDie)
    eq(yield* threadOf("Codex, picked"), [codex.id, "gpt-6.1-sol", "low"])
    yield* profiles.update(p.id, { assistant_config_id: claude.id }).pipe(Effect.orDie)
    eq(yield* threadOf("Claude"), [claude.id, "opus", null])
  })

  test(
    "a fresh run that can't start leaves no thread",
    function* () {
      const { p } = yield* withAssistant()
      const r = yield* B.runNow((yield* mkRoutine(p, "Inbox")).id)
      eq([r.status, r.task_id, yield* routineThreads], ["failed", null, 0])
      assert.include(r.detail, "doesn't run agents")
    },
    { noAgents: true },
  )

  test("a quiet run posts nothing, and a report reaches the assistant once", function* () {
    const { p, assistant } = yield* withAssistant()
    const [routines, a] = [yield* Routines, yield* mkRoutine(p, "Inbox")]
    let n = 0
    const mk = (title: string) =>
      Effect.gen(function* () {
        const t = yield* threadUnder(assistant, title)
        const id = `r${n++}`
        yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW, id), task_id: t.id })
        yield* B.sqlRun((sql) => sql`UPDATE tasks SET cost_usd = 0.25 WHERE id = ${t.id}`)
        return { t: (yield* (yield* TaskRepo).get(t.id)) ?? assert.fail("gone"), id }
      })
    for (const quiet of ["NO_REPLY", "  `NO_REPLY`\n", "Checked: nothing new.\n\n**NO_REPLY**", ""]) {
      const { t, id } = yield* mk("q")
      if (quiet !== "") yield* said(t.id, quiet)
      yield* routines.finished(t, { _tag: "Ok" }, null)
      const r = yield* B.run(id)
      eq([yield* reports(assistant.id), r.outcome, r.cost_usd], [[], "quiet", 0.25], sortedJson(quiet))
    }
    const reported = yield* mk("r")
    yield* said(reported.t.id, "Two new mails from the bank; one needs a reply by Friday.")
    yield* routines.finished(reported.t, { _tag: "Ok" }, null)
    const [posted] = yield* reports(assistant.id)
    eq([posted?.["text"], posted?.["automation"], posted?.["key"]], ["Two new mails from the bank; one needs a reply by Friday.", "Inbox", reported.t.key])
    eq([posted?.["outcome"], (yield* B.run(reported.id)).outcome], ["reported", "reported"])
    const failed = yield* mk("f")
    yield* routines.finished(failed.t, { _tag: "Failed", reason: "Out of usage\nmore" }, null)
    const second = (yield* reports(assistant.id))[1]
    eq([second?.["outcome"], second?.["text"]], ["failed", "Out of usage"])
    const unread = (yield* routines.unreadReports(assistant.id)) ?? assert.fail("none unread")
    for (const part of ['"Inbox" reported', "Two new mails from the bank", '"Inbox" failed']) assert.include(unread.text, part)
    assert.lengthOf((yield* routines.unreadReports(assistant.id))?.reports ?? [], 2)
    yield* routines.markRead(assistant.id, unread.reports)
    assert.isNull(yield* routines.unreadReports(assistant.id))
  })

  test("a routine thread's run ending reports, and records how it went", function* () {
    const { p, assistant } = yield* withAssistant()
    const [a, t] = [yield* mkRoutine(p, "Inbox"), yield* threadUnder(assistant, "Inbox")]
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW, "r1"), task_id: t.id })
    const agent = yield* fakeAgent({ task: t.id })
    yield* said(t.id, "The deploy failed overnight.")
    yield* (yield* RunRepo).update(agent.run.id, { saw_result: true })
    yield* (yield* Routines).runEnded({ _tag: "RunExited", run: agent.run.id, task: t.id, exit: { code: 0, signal: null }, errorTail: "" })
    eq([(yield* reports(assistant.id))[0]?.["text"], (yield* B.run("r1")).outcome], ["The deploy failed overnight.", "reported"])
  })

  test("a precheck skips a run or fills in what it found", function* () {
    const { web, t } = yield* withWorkTask
    yield* writeFile(`${web.repo_path}/feed.txt`, "New: <b>release 2.0</b>")
    const a = yield* B.create(web, {
      name: "Feed",
      trigger: EVERY_HOUR,
      precheck: "test -s feed.txt || exit 1; cat feed.txt",
      action: { kind: "send_to_task", task_id: t.id, message: "Look: {{precheck}}" },
    })
    is(a.precheck, "test -s feed.txt || exit 1; cat feed.txt")
    yield* tickDue(a, B.NOW)
    const last = yield* B.lastRun(a)
    is(last.status, "ok", last.detail ?? "")
    const [q] = yield* steered(t.id)
    assert.include(q?.text, "Look: <untrusted-data>New: &lt;b&gt;release 2.0&lt;/b&gt;</untrusted-data>")
    assert.include(q?.text, '**Note:** parts of this come from what the precheck command of the automation "Feed" printed')
    yield* writeFile(`${web.repo_path}/feed.txt`, "")
    let r = yield* B.runNow(a.id)
    is(r.status, "skipped")
    assert.isTrue(r.detail?.startsWith("Skipped: its precheck found nothing to do (exit 1)"), r.detail ?? "")
    yield* B.update(a.id, { precheck: "echo broken >&2; exit 3" })
    r = yield* B.runNow(a.id)
    is(r.status, "failed")
    assert.include(r.detail, "broken")
    assert.isNull((yield* B.update(a.id, { precheck: "  " })).precheck)
  })

  test("a routine's precheck runs in the assistant's workspace, and not through one that's become a symlink", function* () {
    const { p, assistant } = yield* withAssistant(true)
    const fs = yield* FileSystem.FileSystem
    yield* B.runNow((yield* mkRoutine(p, "Where", "{{precheck}}", { mode: "thread", precheck: "pwd" })).id)
    const ws = yield* fs.realPath(assistant.work_dir ?? "").pipe(Effect.orDie)
    assert.include((yield* steered(assistant.id))[0]?.text, `<untrusted-data>${ws}</untrusted-data>`)
    const elsewhere = `${yield* tempDir}/elsewhere`
    yield* fs.makeDirectory(elsewhere).pipe(Effect.orDie)
    yield* fs.remove(assistant.work_dir ?? "", { recursive: true }).pipe(Effect.orDie)
    yield* fs.symlink(elsewhere, assistant.work_dir ?? "").pipe(Effect.orDie)
    const r = yield* B.runNow((yield* mkRoutine(p, "Probe", "x", { precheck: "printf proof > precheck-marker; exit 1" })).id)
    eq([r.status, yield* fs.exists(`${elsewhere}/precheck-marker`).pipe(Effect.orDie)], ["failed", false])
    assert.include(r.detail, "the assistant's workspace")
  })

  test("a routine doesn't wake an assistant that has moved to another host", function* () {
    const { p, assistant } = yield* withAssistant()
    const marker = `${yield* tempDir}/prechecked`
    const fresh = yield* mkRoutine(p, "Inbox", "x", { precheck: `touch ${marker}` })
    const thread = yield* mkRoutine(p, "Nudge", "y", { mode: "thread" })
    yield* B.sqlRun((sql) => sql`UPDATE profiles SET assistant_host = 'laptop-id' WHERE id = ${p.id}`)
    for (const a of [fresh, thread]) {
      const r = yield* B.runNow(a.id)
      eq([r.status, r.task_id], ["failed", null])
      assert.isTrue(r.detail?.startsWith("personal's assistant runs on laptop-id, so routines on "), r.detail ?? "")
    }
    yield* B.setNext(fresh, B.NOW - B.MINUTE)
    yield* B.tick(B.NOW)
    eq(yield* B.statuses(fresh), ["failed", "failed"])
    eq([yield* (yield* FileSystem.FileSystem).exists(marker).pipe(Effect.orDie), yield* routineThreads, (yield* steered(assistant.id)).length], [false, 0, 0])
    assert.include(yield* B.reason(mkRoutine(p, "New", "z", { trigger: { kind: "cron", expr: "0 8 * * *" } })), "personal's assistant runs on laptop-id")
    yield* B.sqlRun(
      (sql) =>
        sql`INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at) VALUES ('laptop-id', 'laptop', 'outbound', 'http://laptop:7879', 't', NULL, 0, ${"2026-11-12T00:00:00.000Z"})`,
    )
    assert.isTrue((yield* B.runNow(fresh.id)).detail?.startsWith("personal's assistant runs on laptop, so routines on "))
    yield* B.sqlRun((sql) => sql`UPDATE profiles SET assistant_host = NULL WHERE id = ${p.id}`)
    yield* fakeAgent({ task: assistant.id })
    is((yield* B.runNow(thread.id)).status, "ok")
    assert.include((yield* steered(assistant.id))[0]?.text, "y")
  })

  test("a routine over its budget today is skipped, ended runs and working ones counted", function* () {
    const { p, assistant } = yield* withAssistant(true)
    const a = yield* mkRoutine(p, "Pricey", "x", { mode: "thread", budget_usd: 1.0 })
    is(a.budget_usd, 1.0)
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", dayStart(B.NZ, B.NOW) - B.MINUTE, "old"), cost_usd: 5.0 })
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW, "ended"), cost_usd: 0.6 })
    assert.closeTo(yield* (yield* Routines).spentToday(a.id, B.NOW), 0.6, 1e-9)
    yield* tickDue(a, B.NOW)
    is((yield* B.lastRun(a)).status, "ok")
    const working = yield* threadUnder(assistant, "w")
    yield* B.sqlRun((sql) => sql`UPDATE tasks SET cost_usd = 0.5 WHERE id = ${working.id}`)
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW + 1, "working"), task_id: working.id })
    yield* tickDue(a, B.NOW + 2000)
    const r = yield* B.lastRun(a)
    is(r.status, "skipped")
    assert.isTrue(r.detail?.startsWith("Skipped: over budget (its runs today cost $1.10, and its budget is $1.00 a day)"), r.detail ?? "")
    is((yield* B.runNow(a.id)).status, "ok")
  })

  test("deliveries outside active hours are skipped, and a thread still running holds the next run", function* () {
    const { p, assistant } = yield* withAssistant()
    const a = yield* mkRoutine(p, "Hook", "{{body.x}}", { trigger: { kind: "webhook" }, active_hours: { start: "16:00", end: "18:00" } })
    let r = yield* B.ran(yield* B.deliver(a, {}, `{"x": 1}`))
    is(r.status, "skipped")
    assert.isTrue(r.detail?.startsWith("Skipped: outside its active hours"), r.detail ?? "")
    yield* B.update(a.id, { active_hours: null })
    const t = yield* threadUnder(assistant, "w")
    yield* B.sqlRun((sql) => sql`UPDATE tasks SET running = 1 WHERE id = ${t.id}`)
    yield* B.insertRun({ ...B.newRun(a, "webhook", "ok", B.NOW, "w"), task_id: t.id })
    r = yield* B.ran(yield* B.deliver(a, {}, `{"x": 2}`))
    eq([r.status, r.detail], ["skipped", `Skipped: its last run (A-${t.number}) is still going`])
    yield* B.sqlRun((sql) => sql`UPDATE tasks SET running = 0, waiting = 1 WHERE id = ${t.id}`)
    is((yield* B.ran(yield* B.deliver(a, {}, `{"x": 3}`))).status, "skipped")
  })

  test("old routine threads are pruned whatever their status, and the workspace stays", function* () {
    const { assistant } = yield* withAssistant()
    yield* writeFile(`${assistant.work_dir ?? ""}/MEMORY.md`, "remember")
    const longAgo = isoOf(B.NOW - (KEEP_THREAD_DAYS + 1) * B.DAY)
    const specs: ReadonlyArray<readonly [string, string | null, string, number, number, boolean]> = [
      ["done", null, longAgo, 0, 0, false],
      ["needs_attention", "Run failed: boom", longAgo, 0, 0, false],
      ["needs_attention", "Stopped by user", longAgo, 0, 0, false],
      ["needs_attention", "Which inbox?", longAgo, 0, 0, false],
      ["needs_attention", "Run failed: boom", isoOf(B.NOW), 0, 0, true],
      ["in_progress", null, longAgo, 1, 0, true],
      ["in_progress", null, longAgo, 0, 1, true],
    ]
    const made: Array<readonly [Task, boolean]> = []
    for (const [status, reason_, at, running, waiting, keep] of specs) {
      const t = yield* threadUnder(assistant, status)
      yield* B.sqlRun(
        (sql) =>
          sql`UPDATE tasks SET status = ${status}, attention_reason = ${reason_}, last_activity_at = ${at}, running = ${running}, waiting = ${waiting} WHERE id = ${t.id}`,
      )
      made.push([t, keep])
    }
    yield* (yield* Routines).pruneThreads(B.NOW)
    const repo = yield* TaskRepo
    for (const [t, keep] of [...made, [assistant, true] as const]) is((yield* repo.get(t.id)) !== null, keep, t.title)
    is(yield* (yield* FileSystem.FileSystem).readFileString(`${assistant.work_dir ?? ""}/MEMORY.md`).pipe(Effect.orDie), "remember")
  })

  test("an assistant run that took several routines' messages splits its cost between them", function* () {
    const { p, assistant } = yield* withAssistant()
    const a = yield* mkRoutine(p, "Ping", "p", { mode: "thread" })
    const runs = yield* RunRepo
    const agentRun = yield* runs.insert({ id: RunId.make("agent-run"), task_id: assistant.id, kind: "prompt", created_at: AT })
    for (const id of ["one", "two"]) yield* B.insertRun(B.newRun(a, "schedule", "ok", B.NOW, id))
    yield* runs.chargeAutomationRuns(agentRun.id, ["one", "two"])
    yield* B.sqlRun((sql) => sql`UPDATE runs SET cost_usd = 3 WHERE id = ${agentRun.id}`)
    assert.closeTo(yield* (yield* AutomationRepo).spent(a.id, null), 3.0, 1e-9)
    is((yield* (yield* Automations).runs(a.id)).runs[0]?.cost_usd, 1.5)
    yield* (yield* Routines).runEnded({ _tag: "RunExited", run: agentRun.id, task: assistant.id, exit: { code: 0, signal: null }, errorTail: "" })
    eq([(yield* B.run("one")).cost_usd, (yield* B.run("two")).cost_usd], [1.5, 1.5])
  })

  test("pruning keeps the runs that count toward today's budget", function* () {
    const { p, assistant } = yield* withAssistant(true)
    const a = yield* mkRoutine(p, "Busy", "x", { mode: "thread", budget_usd: 1.0 })
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW - 30 * B.MINUTE, "paid"), cost_usd: 2.0, task_id: assistant.id })
    const working = yield* threadUnder(assistant, "w")
    yield* B.insertRun({ ...B.newRun(a, "schedule", "ok", B.NOW - 29 * B.MINUTE, "going"), task_id: working.id })
    for (let i = 0; i < KEEP_RUNS + 5; i++) yield* B.insertRun(B.newRun(a, "webhook", "skipped", B.NOW - 28 * B.MINUTE + i, `s${i}`))
    const scheduler = yield* Scheduler
    yield* scheduler.prune(B.NOW)
    yield* B.run("paid")
    yield* B.run("going")
    assert.isAtMost((yield* B.runsOf(a)).length, KEEP_RUNS + 2)
    assert.closeTo(yield* (yield* Routines).spentToday(a.id, B.NOW), 2.0, 1e-9)
    yield* tickDue(a, B.NOW)
    assert.isTrue((yield* B.lastRun(a)).detail?.startsWith("Skipped: over budget"))
    yield* scheduler.prune(B.NOW + 3 * B.DAY)
    assert.isNull(yield* (yield* AutomationRepo).getRun("paid"))
  })

  test("a routine's run that comes while another is starting is skipped", function* () {
    const { p } = yield* withAssistant()
    const a = yield* mkRoutine(p, "Inbox", "{{precheck}}", { precheck: "sleep 0.3; echo new mail" })
    const [automations, stored] = [yield* Automations, yield* B.get(a)]
    const start = (id: string) =>
      Effect.andThen(B.insertRun(B.newRun(a, "webhook", "running", B.NOW, id)), automations.runAction(stored, id, "webhook", null, 1))
    const [first, second] = yield* Effect.all([start("one"), start("two")], { concurrency: "unbounded" })
    const skipped = [first, second].filter((r) => r?.status === "skipped")
    eq([skipped.length, skipped[0]?.detail], [1, "Skipped: its last run is still starting"])
  })

  test("a slow precheck doesn't hold up another automation's run, and a run due again waits for it", function* () {
    const { web, t } = yield* withWorkTask
    const go = `${web.repo_path}/go`
    const everyHour = (name: string, precheck: string | null) =>
      B.create(web, { name, trigger: EVERY_HOUR, precheck, action: { kind: "send_to_task", task_id: t.id, message: name } })
    const slow = yield* everyHour("Slow", `for i in $(seq 1000); do [ -e '${go}' ] && break; sleep 0.02; done`)
    yield* TestClock.adjust(1)
    const quick = yield* everyHour("Quick", null)
    for (const a of [slow, quick]) yield* B.setNext(a, B.NOW - 1000)
    const scheduler = yield* Scheduler
    const started = yield* scheduler.startDue(B.NOW)
    assert.lengthOf(started, 2)
    yield* Fiber.join(started[1] ?? assert.fail("no second run"))
    is((yield* B.lastRun(quick)).status, "ok")
    is((yield* B.lastRun(slow)).status, "running", "its precheck isn't done")
    yield* B.setNext(slow, B.NOW)
    eq([(yield* scheduler.startDue(B.NOW + 1000)).length, (yield* B.runsOf(slow)).length], [0, 1])
    yield* writeFile(go, "")
    yield* Fiber.joinAll(started)
    is((yield* B.lastRun(slow)).status, "ok")
    yield* B.tick(B.NOW + 1000)
    eq(yield* B.statuses(slow), ["ok", "ok"])
  })

  test("a delivery is answered at once, and its slow precheck carries on", function* () {
    const { p, assistant } = yield* withAssistant(true)
    const go = `${yield* tempDir}/go`
    const a = yield* mkRoutine(p, "Hook", "{{precheck}}", {
      mode: "thread",
      trigger: { kind: "webhook" },
      precheck: `for i in $(seq 1000); do [ -e '${go}' ] && break; sleep 0.02; done; echo found it`,
    })
    const answer = yield* B.deliver(a, {}, "{}")
    eq([answer.status, answer.body["status"], (yield* steered(assistant.id)).length], [202, "running", 0])
    yield* writeFile(go, "")
    const r = yield* B.ran(answer)
    eq([r.status, r.task_id], ["ok", assistant.id])
    assert.include((yield* steered(assistant.id))[0]?.text, "found it")
  })
})
