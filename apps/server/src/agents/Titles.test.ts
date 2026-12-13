import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId, Timestamp } from "@huntaway/contracts"
import type { Status, TaskId, TaskPatch } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { TitleScript } from "./TitleModel.ts"
import { Titles } from "./Titles.ts"
import { spentFromClaude } from "./tokens/calls.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const run = <A, E>(effect: Effect.Effect<A, E, Titles | TitleScript | Tasks | Threads | SqlClient.SqlClient>) => effect.pipe(Effect.provide(TestBoard()))
const newTask = (title: string, description: string, status: Status) =>
  Effect.gen(function* () {
    yield* (yield* SqlClient.SqlClient)`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`.pipe(Effect.orDie)
    return (yield* (yield* Tasks).create({ profile_id: ProfileId.make("p"), title, description, status }, Actor.user).pipe(Effect.orDie)).id
  })
const titleOf = (id: TaskId) =>
  Effect.map(
    Effect.flatMap(Tasks, (t) => t.get(id)),
    (t) => t.title,
  )
const says = (id: TaskId, text: string) => Effect.flatMap(Threads, (t) => t.userMessage(id, text, {})).pipe(Effect.asVoid)
const update = (id: TaskId, patch: TaskPatch) => Effect.flatMap(Tasks, (t) => t.update(id, patch, Actor.user))
const gatePair = () => Effect.all([Deferred.make<void>(), Deferred.make<void>()], { concurrency: "unbounded" })
const release = (gate: Deferred.Deferred<void>, fiber: Fiber.Fiber<void>) => Effect.andThen(Deferred.succeed(gate, undefined), Fiber.join(fiber))
type UsageRow = { readonly purpose: string; readonly task_id: string; readonly model: string; readonly output_tokens: number; readonly cost_usd: number }

describe("Titles", () => {
  it.effect("races first title vs refresh, honours manual rename, and runs generateLater before start", () =>
    run(
      Effect.gen(function* () {
        const titles = yield* Titles
        const script = yield* TitleScript
        const tasks = yield* Tasks

        const keep = yield* newTask("Say hello", "Say hello", "in_review")
        yield* says(keep, "Say it again")
        yield* script.setReply("Keep the task title “Say hello”.")
        yield* titles.refresh(keep)
        assert.deepStrictEqual([yield* titleOf(keep), (yield* script.asked).length], ["Say hello", 1])

        const race = (firstEndsFirst: boolean, refreshed: string, expected: string) =>
          Effect.gen(function* () {
            const task = yield* newTask("Investigate the original issue", "Investigate the original issue", "todo")
            const [[g1, t1], [g2, t2]] = [yield* gatePair(), yield* gatePair()]
            yield* script.push("Fix the original issue", { gate: g1, took: t1 })
            yield* script.push(refreshed, { gate: g2, took: t2 })
            const gen = yield* Effect.forkChild(titles.generate(task))
            yield* Deferred.await(t1)
            yield* says(task, "Instead, add an export button")
            const ref = yield* Effect.forkChild(titles.refresh(task))
            yield* Deferred.await(t2)
            yield* firstEndsFirst ? Effect.andThen(release(g1, gen), release(g2, ref)) : Effect.andThen(release(g2, ref), release(g1, gen))
            assert.strictEqual(yield* titleOf(task), expected)
          })
        yield* race(true, "Add an export button", "Add an export button")
        yield* race(false, "Add an export button", "Add an export button")
        yield* race(true, "KEEP", "Fix the original issue")

        const renamed = yield* newTask("Investigate the original issue", "Investigate the original issue", "todo")
        const [gate, took] = yield* gatePair()
        yield* script.push("Add an export button", { gate, took })
        yield* says(renamed, "Instead, add an export button")
        const ref = yield* Effect.forkChild(titles.refresh(renamed))
        yield* Deferred.await(took)
        yield* update(renamed, { title: "Mine" })
        yield* release(gate, ref)
        assert.strictEqual(yield* titleOf(renamed), "Mine")

        const later = yield* newTask("", "the login page 500s when the password has a quote in it", "todo")
        assert.strictEqual(yield* titleOf(later), "the login page 500s when the password has a quote in it")
        yield* script.setReply("Fix login with quotes in passwords")
        const started = yield* Deferred.make<string>()
        yield* titles.generateLater(
          later,
          tasks.get(later).pipe(
            Effect.flatMap((t) => Deferred.succeed(started, t.title)),
            Effect.orDie,
            Effect.asVoid,
          ),
        )
        assert.strictEqual(yield* Deferred.await(started), "Fix login with quotes in passwords")
        assert.strictEqual((yield* script.asked).at(-1), "<task>\nthe login page 500s when the password has a quote in it\n</task>")
      }),
    ),
  )

  it.effect("ignores agent-queued messages, respects pinning, handles invalid/failed replies, and records call usage", () =>
    run(
      Effect.gen(function* () {
        const titles = yield* Titles
        const script = yield* TitleScript
        const sql = yield* SqlClient.SqlClient
        const refreshWith = (id: TaskId, r: string | null) => Effect.andThen(script.setReply(r), titles.refresh(id))

        const queued = yield* newTask("Add search", "", "in_progress")
        const enqueue = (text: string, source: string) =>
          sql`INSERT INTO task_queue (task_id, text, source, created_at) VALUES (${queued}, ${text}, ${source}, ${AT})`.pipe(Effect.orDie)
        yield* enqueue("Build a payment gateway", "agent")
        yield* refreshWith(queued, "Build a payment gateway")
        assert.deepStrictEqual(yield* script.asked, [])
        yield* enqueue("and cache the results", "user")
        yield* titles.refresh(queued)
        const qAsked = yield* script.asked
        assert.isTrue(qAsked.length === 1 && (qAsked[0] ?? "").includes("and cache the results") && !(qAsked[0] ?? "").includes("payment"), String(qAsked))

        const task = yield* newTask("Fix login", "The login page 500s", "in_review")
        yield* says(task, "Now add a logout button")
        yield* refreshWith(task, '"Add a logout button."')
        assert.strictEqual(yield* titleOf(task), "Add a logout button")
        const first = (yield* script.asked).at(-1) ?? ""
        assert.isTrue(first.includes("<title>Fix login</title>") && first.includes("Now add a logout button"), first)

        assert.isTrue((yield* update(task, { title: "Logout" })).title_pinned)
        const n1 = (yield* script.asked).length
        yield* refreshWith(task, "Something else")
        assert.deepStrictEqual([yield* titleOf(task), (yield* script.asked).length], ["Logout", n1])
        assert.isTrue((yield* update(task, { title: "Logout", status: "in_progress" })).title_pinned)
        assert.isFalse((yield* update(task, { title_pinned: false })).title_pinned)
        yield* titles.refresh(task)
        assert.deepStrictEqual([yield* titleOf(task), (yield* script.asked).length], ["Something else", n1 + 1])

        yield* refreshWith(task, "KEEP")
        assert.strictEqual(yield* titleOf(task), "Something else")
        const n2 = (yield* script.asked).length
        yield* refreshWith(task, "The latest message asks for a manual button in project settings, which is a new goal, so the title should change")
        assert.deepStrictEqual([yield* titleOf(task), (yield* script.asked).length], ["Something else", n2 + 2])
        yield* refreshWith(task, null)
        assert.strictEqual(yield* titleOf(task), "Something else")

        const usageTask = yield* newTask("Fix login", "The login page 500s", "in_review")
        yield* script.setSpent(
          spentFromClaude({
            type: "result",
            modelUsage: { "claude-haiku-5-5": { inputTokens: 2, outputTokens: 7, cacheCreationInputTokens: 600, costUSD: 0.0002 } },
          }),
        )
        yield* says(usageTask, "Now add a logout button")
        yield* refreshWith(usageTask, "Add a logout button")
        yield* says(usageTask, "And a sign-up page")
        yield* refreshWith(usageTask, null)
        const kept =
          yield* sql<UsageRow>`SELECT purpose, task_id, model, output_tokens, cost_usd FROM call_usage WHERE task_id = ${usageTask} ORDER BY id`.pipe(
            Effect.orDie,
          )
        const row = ["title", usageTask, "claude-haiku-5-5", 7, 0.0002]
        assert.deepStrictEqual(
          kept.map((r) => [r.purpose, r.task_id, r.model, r.output_tokens, r.cost_usd]),
          [row, row],
        )
      }),
    ),
  )
})
