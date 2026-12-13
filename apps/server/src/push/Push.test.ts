import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema } from "effect"
import type { FileSystem, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { PushSubscriptionId, RequestId, TaskId, Timestamp } from "@huntaway/contracts"
import type { PushEvents, PushEventsPatch, Task } from "@huntaway/contracts"
import { fakePushService, pushDevice, tempDir, TestBoard } from "@huntaway/testing"
import type { FakePushService, PushDeviceKeys } from "@huntaway/testing"
import { PermissionRepo } from "../permissions/PermissionRepo.ts"
import { Actor } from "../platform/Changes.ts"
import { Events } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Push } from "./Push.ts"
import { DEFAULT_EVENTS } from "./rules.ts"

type Env = Push | Events | Identity | Profiles | Projects | Tasks | TaskRepo | PermissionRepo | SqlClient.SqlClient | FileSystem.FileSystem | Scope.Scope
const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const test = <A, E>(name: string, body: Effect.Effect<A, E, Env>) => it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard())))
const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const OFF_4: PushEventsPatch = { attention: false, review: false, merge: false, done: false }
const ALL_OFF: PushEventsPatch = { attention: false, review: false, merge: false, done: false, reports: false }
const offWith = (over: PushEventsPatch): PushEventsPatch => Object.assign({}, ALL_OFF, over)
const ev = (over: Partial<PushEvents> = {}): PushEvents => Object.assign({}, DEFAULT_EVENTS, over)
const msg = (title: string, body: string, url: string, tag: string, more: Record<string, unknown> = {}) => ({ title, body, url, tag, ...more })
const b64 = (b: Uint8Array) => Buffer.from(b).toString("base64url")
const withf = (t: Task, fields: Partial<Task> = {}): Task => Object.assign({}, t, fields)
const emit = (t: Task, fields: Partial<Task> = {}) => Effect.flatMap(Events, (events) => events.emit({ type: "task", task: withf(t, fields) }))
const idle = Effect.flatMap(Push, (push) => push.idle)
const next = (s: FakePushService, d: PushDeviceKeys) => Effect.map(s.next, (got) => ({ ...got, message: d.read(got.body) }))
const nextBody = (s: FakePushService, d: PushDeviceKeys) => Effect.map(next(s, d), (g) => g.message.body)
const review = (state: "running" | "passed"): Task["review"] => ({
  thread_id: TaskId.make("review"),
  state,
  head: null,
  summary: null,
  issues: [],
  fixes: 0,
  extra_rounds: 0,
  updated_at: AT,
  reviewers: [],
})

const device = (service: FakePushService, name: string, events?: PushEventsPatch) =>
  Effect.gen(function* () {
    const keys = pushDevice()
    return { ...keys, id: (yield* (yield* Push).subscribe({ endpoint: service.endpoint(name), keys: keys.keys, name, events })).id }
  })

const projectTask = Effect.gen(function* () {
  const profile = yield* (yield* Profiles).create({ name: "work" })
  const web = yield* (yield* Projects).create({ profile_id: profile.id, name: "Web", key: "WEB", repo_path: `${yield* tempDir}/web` })
  return yield* (yield* Tasks).create({ project_id: web.id, title: "Fix the login", status: "in_progress" }, Actor.user)
})

const assistantOf = (t: Task) =>
  Effect.gen(function* () {
    const made = yield* (yield* Tasks).create({ profile_id: t.profile_id, title: "Assistant" }, Actor.user)
    const repo = yield* TaskRepo
    yield* repo.write(made.id, { task_type: "assistant" }, AT)
    const mine = (yield* repo.get(made.id)) ?? (yield* Effect.die("the assistant is gone"))
    yield* emit(mine)
    return mine
  })

const askPrompt = (t: Task, id: string, tool: string, input: unknown = {}, attention_reason?: string) =>
  Effect.gen(function* () {
    const reqId = RequestId.make(id)
    const enc = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(input).pipe(Effect.orDie)
    yield* (yield* PermissionRepo).insert({
      id: reqId,
      task_id: t.id,
      write_no: 0,
      tool_name: tool,
      input: enc,
      kind: "tool",
      call_id: `call-${id}`,
      expires_at: null,
      rule: null,
      created_at: AT,
      run_id: null,
      control_id: null,
    })
    yield* emit(t, { running: true, status: "needs_attention", ...(attention_reason === undefined ? {} : { attention_reason }) })
    return reqId
  })

describe("Push", () => {
  test(
    "devices subscribe, update partial events, keep stored defaults, reject bad inputs, and unsubscribe",
    Effect.gen(function* () {
      const push = yield* Push
      const info = yield* push.info
      eq([Buffer.from(info.public_key, "base64url").length, info.subscriptions, (yield* push.info).public_key], [65, [], info.public_key])

      const [keys, endpoint] = [pushDevice().keys, "https://push.example.com/send/abc"]
      const sub = yield* push.subscribe({ endpoint, keys, name: "Pixel" })
      eq([sub.events, sub.name, "auth" in sub || "p256dh" in sub], [ev(), "Pixel", false])
      assert.isTrue((yield* push.update(sub.id, { events: { attention: true, review: false, merge: true, done: false } })).events.merge)
      const again = yield* push.subscribe({ endpoint, keys, name: "Pixel 8" })
      eq([again.id, again.name, again.events.merge, (yield* push.info).subscriptions.length], [sub.id, "Pixel 8", true, 1])

      const refused: ReadonlyArray<readonly [Parameters<typeof push.subscribe>[0], string]> = [
        [{ endpoint: "http://push.example.com/x", keys }, "https"],
        [{ endpoint: "not a url", keys }, "URL"],
        [{ endpoint, keys: { p256dh: b64(new Uint8Array(65).fill(4)), auth: b64(new Uint8Array(16).fill(1)) } }, "p256dh"],
        [{ endpoint, keys: { p256dh: keys.p256dh, auth: b64(new Uint8Array(8).fill(1)) } }, "auth"],
      ]
      for (const [input, why] of refused) assert.include((yield* Effect.flip(push.subscribe(input))).reason, why)

      yield* push.unsubscribe(sub.id)
      assert.strictEqual((yield* Effect.flip(push.unsubscribe(sub.id)))._tag, "SubscriptionNotFound")
      assert.strictEqual((yield* Effect.flip(push.update(PushSubscriptionId.make("nope"), { name: "x" })))._tag, "SubscriptionNotFound")
      eq((yield* push.info).subscriptions, [])

      const ep2 = "https://push.example.com/a"
      const sub2 = yield* push.subscribe({ endpoint: ep2, keys, events: { merge: true } })
      eq(sub2.events, ev({ merge: true }))
      const on = yield* push.update(sub2.id, { events: { replies: true, reports: false } })
      eq([on.events.replies, on.events.reports, on.events.merge], [true, false, true])
      const kept = yield* push.update(sub2.id, { events: { attention: false, review: true, merge: false, done: false } })
      eq([kept.events, (yield* push.subscribe({ endpoint: ep2, keys })).events], [ev({ attention: false, replies: true, reports: false }), kept.events])
      const sql = yield* SqlClient.SqlClient
      yield* sql`UPDATE push_subscriptions SET events = '{"attention":true,"review":true,"merge":false,"done":false}' WHERE id = ${sub2.id}`.pipe(Effect.orDie)
      eq((yield* push.info).subscriptions[0]?.events, ev({ reports: false }))
    }),
  )

  test(
    "task events are pushed encrypted to subscribed devices, respecting user-move grace and review settle",
    Effect.gen(function* () {
      const [push, service, host] = [yield* Push, yield* fakePushService, (yield* Identity).hostId]
      const phone = yield* device(service, "phone", { attention: true, review: false, merge: true, done: true })
      const reviewer = yield* device(service, "other", offWith({ review: true }))
      yield* idle
      const t = yield* projectTask

      yield* emit(t, { status: "needs_attention", attention_reason: "Approve Bash?", running: true })
      const got = yield* next(service, phone)
      eq(
        got.message,
        msg(`WEB-${t.number} Fix the login`, "Needs attention: Approve Bash?", `/t/${t.id}`, `${host}:${t.id}`, { task_id: t.id, event: "attention" }),
      )
      const h = (k: string) => String(got.headers[k])
      eq([got.path, h("content-encoding"), h("ttl"), h("urgency"), h("topic").length], ["/push/phone", "aes128gcm", "86400", "high", 32])
      assert.isTrue(h("authorization").startsWith("vapid t=") && h("authorization").endsWith(`, k=${(yield* push.info).public_key}`))
      yield* idle
      assert.isNotNull((yield* push.info).subscriptions.find((s) => s.id === phone.id)?.last_sent_at)

      yield* push.noteMove(t.id, "ready_for_merge")
      yield* emit(t, { status: "ready_for_merge" })
      yield* emit(t, { status: "done", resolution: "done" })
      const done = yield* next(service, phone)
      eq([done.message.body, done.message.event, done.headers["urgency"]], ["Done", "done", "normal"])
      yield* idle
      eq(yield* service.waiting, [], "the device that only wants reviews got one")

      yield* push.noteMove(t.id, "ready_for_merge")
      yield* TestClock.adjust("16 seconds")
      yield* emit(t, { status: "ready_for_merge" })
      assert.strictEqual(yield* nextBody(service, phone), "Ready for merge")

      const working = withf(t, { running: true })
      yield* emit(working)
      yield* emit(working, { status: "in_review", running: false })
      yield* emit(working, { status: "in_review", running: false, review: review("running") })
      yield* emit(working, { status: "in_review", running: false, review: review("passed") })
      yield* idle
      yield* TestClock.adjust("4 seconds")
      yield* idle
      eq(yield* service.waiting, [])
      yield* TestClock.adjust("1 second")
      assert.strictEqual(yield* nextBody(service, reviewer), "Ready to review: its review passed")
      yield* idle
      eq(yield* service.waiting, [])
    }),
  )

  test(
    "dropped subscriptions are deleted and test pushes succeed on 201",
    Effect.gen(function* () {
      const [push, service] = [yield* Push, yield* fakePushService]
      yield* service.answer(500)
      const phone = yield* device(service, "phone")
      const failed = yield* Effect.flip(push.test(phone.id))
      assert.isTrue(failed._tag === "PushFailed" && failed.reason.includes("500"))
      yield* service.next
      assert.include((yield* push.info).subscriptions[0]?.last_error ?? "", "500")

      yield* service.answer(410)
      assert.strictEqual((yield* Effect.flip(push.test(phone.id)))._tag, "PushFailed")
      yield* service.next
      eq((yield* push.info).subscriptions, [])

      yield* service.answer(201)
      const again = yield* device(service, "again")
      yield* push.test(again.id)
      eq((yield* next(service, again)).message, msg("Huntaway", "Push notifications work on this device.", "/settings/notifications", "test"))
    }),
  )

  test(
    "routine reports and assistant replies are pushed to subscribed devices only",
    Effect.gen(function* () {
      const [service, events, host] = [yield* fakePushService, yield* Events, (yield* Identity).hostId]
      const reporter = yield* device(service, "reporter", OFF_4)
      const replier = yield* device(service, "replier", offWith({ replies: true }))
      yield* device(service, "quiet", ALL_OFF)
      yield* idle

      const report = (id: string, outcome: "reported" | "failed" | "asked", text: string) =>
        events.emit({ type: "routine_report", id, task_id: TaskId.make("routine-run"), automation: "Morning brief", outcome, text })
      yield* report("m1", "reported", "## Today\n\n**Dentist at 9:30**; two mails need you.\nMore lines")
      eq(
        (yield* next(service, reporter)).message,
        msg("Morning brief", "Today", "/t/routine-run", `${host}:routine-run:report:m1`, { task_id: "routine-run", event: "report" }),
      )
      yield* report("m2", "failed", "Out of usage")
      assert.strictEqual(yield* nextBody(service, reporter), "Failed: Out of usage")
      yield* report("m3", "asked", "Which calendar?")
      yield* idle
      eq(yield* service.waiting, [], "pushed what it shouldn't have")

      const mine = yield* assistantOf(yield* projectTask)
      yield* events.emit({ type: "assistant_reply", task_id: mine.id, profile_id: mine.profile_id })
      eq(
        (yield* next(service, replier)).message,
        msg(`${mine.key} Assistant`, "Replied", `/t/${mine.id}`, `${host}:${mine.id}:reply`, { task_id: mine.id, event: "reply" }),
      )
      yield* emit(mine, { id: TaskId.make("routine"), task_type: "routine" })
      yield* events.emit({ type: "assistant_reply", task_id: TaskId.make("routine"), profile_id: mine.profile_id })
      yield* events.emit({ type: "assistant_reply", task_id: TaskId.make("nope"), profile_id: mine.profile_id })
      yield* idle
      eq(yield* service.waiting, [], "pushed what it shouldn't have")
    }),
  )

  test(
    "prompts suppress duplicate attention, scrub secrets, and default to assistant-only",
    Effect.gen(function* () {
      const [service, host] = [yield* fakePushService, (yield* Identity).hostId]
      const phone = yield* device(service, "phone", { attention: true, review: true, prompts: "all" })
      const other = yield* device(service, "other", { attention: true, prompts: "off" })
      const asst = yield* device(service, "asst", OFF_4)
      yield* idle
      const t = yield* projectTask
      yield* emit(t, { running: true })
      const req = yield* askPrompt(t, "r1", "Bash", { command: "rm -rf /tmp/secret-stuff" }, "Approve Bash?")
      yield* idle
      const pushes = yield* service.waiting
      const read = (path: string, d: PushDeviceKeys) => pushes.filter((g) => g.path === path).map((g) => d.read(g.body))
      eq(read("/push/phone", phone), [
        msg(`WEB-${t.number} Fix the login`, "Approve Bash?", `/t/${t.id}`, `${host}:${t.id}:${req}`, { task_id: t.id, event: "prompt", request_id: req }),
      ])
      eq([read("/push/other", other).map((m) => m.event), read("/push/asst", asst)], [["attention"], []])
      assert.isFalse(pushes.some((g) => (g.path === "/push/phone" ? phone : other).decrypt(g.body).includes("secret-stuff")))

      yield* emit(t, { running: false, status: "in_progress", attention_reason: null })
      yield* emit(t, { running: false, status: "needs_attention", attention_reason: "The run failed" })
      yield* idle
      const later = (yield* service.waiting).filter((g) => g.path === "/push/phone").map((g) => phone.read(g.body))
      eq(
        later.map((m) => [m.event, m.body]),
        [["attention", "Needs attention: The run failed"]],
      )

      yield* (yield* Push).unsubscribe(phone.id)
      yield* (yield* Push).unsubscribe(other.id)
      const mine = yield* assistantOf(t)
      yield* emit(mine, { running: true })
      yield* askPrompt(mine, "c1", "AskUserQuestion", { questions: [{ question: "Which account?" }] })
      const first = (yield* next(service, asst)).message
      eq([first.task_id, first.body], [mine.id, "The agent has questions for you"])
      yield* askPrompt(mine, "c2", "ExitPlanMode", { plan: "# Plan: send it" }, "Plan ready")
      assert.strictEqual(yield* nextBody(service, asst), "Plan ready for approval")
      yield* askPrompt(mine, "c3", "mcp__gmail__send", { to: "someone@example.com" }, "Approve mcp__gmail__send?")
      const got = yield* service.next
      assert.strictEqual(asst.read(got.body).body, "Approve mcp__gmail__send?")
      assert.notInclude(asst.decrypt(got.body), "example.com")
      yield* emit(mine, { running: true, status: "needs_attention", attention_reason: "Still waiting" })
      yield* idle
      eq(yield* service.waiting, [])
    }),
  )
})
