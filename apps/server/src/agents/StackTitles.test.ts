import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Exit } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { AgentConfigId, ProfileId, TaskId, Timestamp } from "@huntaway/contracts"
import type { NewTask, Task } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change } from "../mcp/tools/tests/wait.ts"
import { Actor } from "../platform/Changes.ts"
import { Projects } from "../projects/Projects.ts"
import { stackOf } from "../tasks/lanes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { StackTitles } from "./StackTitles.ts"
import { parseStackReply, stackInput } from "./stackTitles/text.ts"
import { TitleScript } from "./TitleModel.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const P = ProfileId.make("p")
const NONE = [null, null, false] as const

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) => effect.pipe(Effect.scoped, Effect.provide(TestBoard()))
const profile = (id: string) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (${id}, ${id}, ${AT})`.pipe(Effect.orDie)).pipe(
    Effect.as(ProfileId.make(id)),
  )
const landsAfter = (t: Task, below: Task | null) =>
  Effect.flatMap(Tasks, (tasks) =>
    tasks.change(t.id, () => ({ start_from: below === null ? null : { type: "task", task_id: below.id } }), Actor.user).pipe(Effect.orDie),
  )
const mk = (title: string, below: Task | null = null, more: Partial<NewTask> = {}, profileId: ProfileId = P) =>
  Effect.gen(function* () {
    yield* profile(profileId)
    const made = yield* (yield* Tasks).create({ profile_id: profileId, title, ...more }, Actor.user).pipe(Effect.orDie)
    return below === null ? made : yield* landsAfter(made, below)
  })
const mk2 = (a: string, b: string) => Effect.flatMap(mk(a), (x) => Effect.map(mk(b, x), (y) => [x, y] as const))
const mk3 = (a: string, b: string, c: string) => Effect.flatMap(mk2(a, b), ([x, y]) => Effect.map(mk(c, y), (z) => [x, y, z] as const))
const mk4 = (a: string, b: string, c: string, d: string) => Effect.flatMap(mk3(a, b, c), ([x, y, z]) => Effect.map(mk(d, z), (w) => [x, y, z, w] as const))
const reload = (id: TaskId) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (r) => r.get(id)),
    (t) => t ?? assert.fail(`task ${id} is gone`),
  )
const fields = (id: TaskId) => Effect.map(reload(id), (t) => [t.stack_title, t.stack_description, t.stack_pinned] as const)
const refused = (e: Exit.Exit<unknown, unknown>) => (Exit.isFailure(e) ? String(e.cause) : "")
const tick5 = Effect.andThen(
  Effect.flatMap(Reactor, (r) => r.idle),
  TestClock.adjust("5 seconds"),
)
const settled = Effect.gen(function* () {
  const reactor = yield* Reactor
  const stacks = yield* StackTitles
  for (let i = 0; i < 2; i++) {
    yield* tick5
    yield* stacks.settled
    yield* reactor.idle
  }
})
const reply = (text: string) => Effect.flatMap(TitleScript, (s) => s.setReply(text))
const asked = Effect.flatMap(TitleScript, (s) => s.asked)
const update = (id: TaskId, body: Parameters<StackTitles["Service"]["update"]>[1]) => Effect.flatMap(StackTitles, (s) => s.update(id, body))
const del = (id: TaskId) => Effect.flatMap(Tasks, (t) => t.delete(id, { deleteBranch: false }, Actor.user).pipe(Effect.orDie))
const edit = (id: TaskId, patch: Partial<Pick<Task, "title" | "description" | "status" | "starred" | "merges_into">>) =>
  Effect.flatMap(Tasks, (t) => t.change(id, () => patch, Actor.user).pipe(Effect.orDie))
const eqReply = (raw: string, title: string | null, description: string | null = null) =>
  assert.deepStrictEqual(parseStackReply(raw), title === null ? null : { title, description }, raw)
const expectErr = (id: TaskId, body: Parameters<StackTitles["Service"]["update"]>[1], tag: string) =>
  Effect.map(Effect.exit(update(id, body)), (e) => assert.include(refused(e), tag))

describe("stack titles", () => {
  it.effect("writes on bottom, ignores non-text edits, excludes merges_into, and debounces/serializes concurrent writes", () =>
    run(
      Effect.gen(function* () {
        yield* reply("Title: Ship the login rework\nDescription: Rebuilds login on sessions. In two steps.")
        const a = yield* mk("Add the session table", null, { description: "Sessions in SQLite" })
        yield* settled
        assert.strictEqual((yield* asked).length, 0)
        const b = yield* mk("Use sessions in login", a)
        yield* settled
        assert.deepStrictEqual(yield* asked, [
          `<stack>\n<task n="1">\n<title>Add the session table</title>\n<description>\nSessions in SQLite\n</description>\n</task>\n<task n="2">\n<title>Use sessions in login</title>\n</task>\n</stack>`,
        ])
        assert.deepStrictEqual(
          [yield* fields(a.id), yield* fields(b.id)],
          [["Ship the login rework", "Rebuilds login on sessions. In two steps.", false], NONE],
        )

        yield* edit(b.id, { status: "in_progress" })
        yield* edit(a.id, { starred: true })
        yield* settled
        assert.strictEqual((yield* asked).length, 1)

        yield* reply("Title: Ship sessions\nDescription: Login and logout on sessions.")
        yield* edit(b.id, { description: "And logout" })
        yield* settled
        assert.deepStrictEqual([(yield* asked).length, yield* fields(a.id)], [2, ["Ship sessions", "Login and logout on sessions.", false]])
        yield* edit(b.id, { title: "Move login to sessions" })
        yield* settled
        assert.isTrue((yield* asked).length === 3 && ((yield* asked)[2] ?? "").includes("<title>Move login to sessions</title>"))

        const project = yield* (yield* Projects)
          .create({ profile_id: P, name: "web", key: "WEB", repo_path: `${yield* tempDir}/no-such-repo` })
          .pipe(Effect.orDie)
        yield* reply("Title: Dark mode\nDescription: Adds a dark theme.")
        const tasks = yield* Tasks
        const first = yield* tasks.create({ project_id: project.id, title: "Theme tokens", use_worktree: true }, Actor.user).pipe(Effect.orDie)
        yield* tasks.create({ project_id: project.id, title: "Dark palette", use_worktree: true, start_from: "WEB-1" }, Actor.user).pipe(Effect.orDie)
        yield* tasks.create({ project_id: project.id, title: "Into it", use_worktree: true, merges_into: "WEB-1" }, Actor.user).pipe(Effect.orDie)
        yield* settled
        assert.isTrue((yield* asked).length === 4 && !((yield* asked)[3] ?? "").includes("Into it"))
        assert.deepStrictEqual(yield* fields(first.id), ["Dark mode", "Adds a dark theme.", false])

        yield* reply("Title: Four steps\nDescription: All four.")
        const [f1, f2, f3] = yield* mk4("One", "Two", "Three", "Four")
        yield* edit(f2.id, { description: "more" })
        yield* edit(f2.id, { description: "more still" })
        yield* settled
        assert.isTrue(
          (yield* asked).length === 5 && ((yield* asked)[4] ?? "").includes("<title>Four</title>") && ((yield* asked)[4] ?? "").includes("more still"),
        )

        const [gate, took] = [yield* Deferred.make<void>(), yield* Deferred.make<void>()]
        yield* (yield* TitleScript).push("Title: Slow\nDescription: x", { gate, took })
        yield* edit(f3.id, { title: "Three, changed" })
        yield* tick5
        yield* Deferred.await(took)
        yield* edit(f3.id, { title: "Three, changed again" })
        yield* tick5
        assert.strictEqual((yield* asked).length, 6)
        yield* Deferred.succeed(gate, undefined)
        yield* settled
        assert.deepStrictEqual([(yield* asked).length, (yield* reload(f1.id)).stack_title], [7, "Four steps"])
        assert.include((yield* asked)[6] ?? "", "Three, changed again")
      }),
    ),
  )

  it.effect("orders forks, skips done stacks, pins manual edits, and rejects invalid updates", () =>
    run(
      Effect.gen(function* () {
        yield* reply("Title: Search\nDescription: Search everywhere.")
        const a = yield* mk("Index")
        const b = yield* mk("Query", a)
        const c = yield* mk("Beside it", a)
        const d = yield* mk("Ranking", b)
        yield* settled
        const rows = yield* (yield* TaskRepo).list({ _tag: "Projectless", profile_id: P })
        for (const t of [a, b, c, d]) assert.strictEqual(stackOf(rows, yield* reload(t.id))?.bottom.id, a.id)
        assert.deepStrictEqual(
          stackOf(rows, yield* reload(c.id))?.levels.map((t) => t.title),
          ["Index", "Query", "Ranking", "Beside it"],
        )
        assert.deepStrictEqual([(yield* asked).length, (yield* reload(a.id)).stack_title], [1, "Search"])
        assert.isTrue(
          ((yield* asked)[0] ?? "").includes(`<task n="3">\n<title>Ranking</title>`) &&
            ((yield* asked)[0] ?? "").includes(`<task n="4" lands_after="1">\n<title>Beside it</title>`),
        )

        yield* reply("Title: Done work\nDescription: Old.")
        const da = yield* mk("A", null, { status: "done" })
        yield* mk("B", da, { status: "done" })
        yield* settled
        assert.strictEqual((yield* asked).length, 1)
        yield* update(da.id, { regenerate: true }).pipe(Effect.orDie)
        yield* settled
        assert.deepStrictEqual(yield* fields(da.id), ["Done work", "Old.", false])

        yield* reply("Title: Model's\nDescription: The model's.")
        const [pa, pb] = yield* mk2("PA", "PB")
        yield* settled
        const n = (yield* asked).length
        const t = yield* update(pb.id, { title: "  Mine  " }).pipe(Effect.orDie)
        assert.deepStrictEqual([t.id, t.stack_title, t.stack_description, t.stack_pinned], [pa.id, "Mine", "The model's.", true])
        yield* update(pa.id, { description: "My own." }).pipe(Effect.orDie)
        yield* mk("PC", pb)
        yield* edit(pb.id, { description: "changed" })
        yield* settled
        assert.deepStrictEqual([(yield* asked).length, yield* fields(pa.id)], [n, ["Mine", "My own.", true]])
        assert.isFalse((yield* update(pb.id, { regenerate: true }).pipe(Effect.orDie)).stack_pinned)
        yield* settled
        assert.deepStrictEqual([(yield* asked).length, yield* fields(pa.id)], [n + 1, ["Model's", "The model's.", false]])

        for (const body of [{}, { title: "x", regenerate: true }, { title: "x".repeat(201) }]) yield* expectErr(pb.id, body, "StackInvalid")
        yield* expectErr((yield* mk("Alone")).id, { title: "x" }, "StackInvalid")
        yield* expectErr(TaskId.make("nope"), { title: "x" }, "TaskNotFound")
        const theirs = yield* mk("Theirs", null, {}, ProfileId.make("q"))
        yield* change(theirs.id, { start_from: { type: "task", task_id: pa.id } })
        yield* expectErr(theirs.id, { title: "Taken" }, "StackInvalid")
        assert.strictEqual((yield* reload(pa.id)).stack_title, "Model's")
      }),
    ),
  )

  it.effect("transfers or clears fields across new bottoms, joins, splits, and level deletions", () =>
    run(
      Effect.gen(function* () {
        yield* reply("Title: First\nDescription: One.")
        const [a, b] = yield* mk2("A", "B")
        yield* settled
        yield* update(a.id, { title: "Pinned" }).pipe(Effect.orDie)
        const z = yield* mk("Z")
        yield* landsAfter(yield* reload(a.id), z)
        yield* settled
        assert.deepStrictEqual([yield* fields(z.id), yield* fields(a.id), (yield* asked).length], [["Pinned", "One.", true], NONE, 1])

        yield* reply("Title: Other\nDescription: Two.")
        const [x, y] = yield* mk2("X", "Y")
        yield* settled
        assert.deepStrictEqual(yield* fields(x.id), ["Other", "Two.", false])
        yield* update(z.id, { regenerate: true }).pipe(Effect.orDie)
        yield* settled
        assert.strictEqual((yield* reload(z.id)).stack_title, "Other")
        yield* reply("Title: Joined\nDescription: Both.")
        yield* landsAfter(yield* reload(z.id), y)
        yield* settled
        assert.deepStrictEqual(yield* fields(x.id), ["Joined", "Both.", false])
        for (const t of [z, a, b, y]) assert.deepStrictEqual(yield* fields(t.id), NONE, t.title)
        assert.include((yield* asked).at(-1) ?? "", "<title>B</title>")

        yield* reply("Title: Whole\nDescription: All of it.")
        const [s1, s2, s3] = yield* mk4("S1", "S2", "S3", "S4")
        yield* settled
        yield* update(s1.id, { title: "Kept" }).pipe(Effect.orDie)
        yield* reply("Title: Split off\nDescription: The top.")
        yield* landsAfter(yield* reload(s3.id), null)
        yield* settled
        assert.deepStrictEqual(
          [yield* fields(s1.id), yield* fields(s3.id)],
          [
            ["Kept", "All of it.", true],
            ["Split off", "The top.", false],
          ],
        )
        yield* edit(s2.id, { merges_into: s1.id })
        yield* settled
        assert.deepStrictEqual(yield* fields(s1.id), NONE)

        yield* reply("Title: Gen\nDescription: Generated.")
        const [d1a, d1b] = yield* mk3("D1A", "D1B", "D1C")
        yield* settled
        yield* update(d1a.id, { title: "Mine" }).pipe(Effect.orDie)
        yield* del(d1a.id)
        yield* settled
        assert.deepStrictEqual(yield* fields(d1b.id), ["Mine", "Generated.", true])

        const [d2a, d2b] = yield* mk3("D2A", "D2B", "D2C")
        yield* settled
        yield* reply("Title: After\nDescription: Without A2.")
        yield* del(d2a.id)
        yield* settled
        assert.deepStrictEqual(yield* fields(d2b.id), ["After", "Without A2.", false])
        assert.notInclude((yield* asked).at(-1) ?? "", "D2A")

        yield* reply("Title: Gen\nDescription: Generated.")
        const [d3a, d3b, d3c] = yield* mk3("D3A", "D3B", "D3C")
        yield* settled
        assert.strictEqual((yield* reload(d3a.id)).stack_title, "Gen")
        yield* del(d3b.id)
        yield* settled
        assert.deepStrictEqual([yield* fields(d3a.id), yield* fields(d3c.id)], [NONE, NONE])

        const [d4a, d4b] = yield* mk2("D4A", "D4B")
        yield* settled
        assert.strictEqual((yield* reload(d4a.id)).stack_title, "Gen")
        yield* del(d4b.id)
        yield* settled
        assert.deepStrictEqual(yield* fields(d4a.id), NONE)
      }),
    ),
  )

  it.effect("backfills pre-existing stacks once, uses Claude/Codex login, hands fields on split, and parses replies", () =>
    run(
      Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient
        const [a, b, d, e] = [yield* mk("A"), yield* mk("B"), yield* mk("D", null, { status: "done" }), yield* mk("E", null, { status: "done" })]
        yield* change(b.id, { start_from: { type: "task", task_id: a.id } })
        yield* change(e.id, { start_from: { type: "task", task_id: d.id } })
        yield* reply("Title: Upgraded\nDescription: From before.")
        yield* (yield* Reactor).idle
        yield* TestClock.adjust("60 seconds")
        yield* settled
        assert.deepStrictEqual([(yield* asked).length, yield* fields(a.id)], [1, ["Upgraded", "From before.", false]])
        yield* (yield* StackTitles).resume
        yield* TestClock.adjust("60 seconds")
        yield* settled
        assert.strictEqual((yield* asked).length, 1)

        yield* reply("Title: T\nDescription: D.")
        let seen = (yield* (yield* TitleScript).runtimes).length
        for (const agent of ["codex", "claude"] as const) {
          const id = AgentConfigId.make(`cfg-${agent}`)
          yield* sql`INSERT INTO agent_configs ${sql.insert({ id, name: agent, config_dir: `/tmp/.${agent}-a`, agent, created_at: AT })}`.pipe(Effect.orDie)
          yield* sql`UPDATE profiles SET claude_config_ids = ${`["${id}"]`} WHERE id = 'p'`.pipe(Effect.orDie)
          const bottom = yield* mk(`On ${agent}`, null, { claude_config_id: id })
          yield* mk("Above", bottom)
          yield* settled
          const runtimes = yield* (yield* TitleScript).runtimes
          assert.deepStrictEqual([runtimes.slice(seen), (yield* reload(bottom.id)).stack_title], [[agent], "T"])
          seen = runtimes.length
        }

        for (const how of ["deleted", "detached"] as const)
          for (const pinned of [true, false]) {
            const what = `${how}, ${pinned ? "pinned" : "unpinned"}`
            yield* reply("Title: Whole\nDescription: All four.")
            const [s1, s2, s3] = yield* mk4(`A ${what}`, `B ${what}`, `C ${what}`, `D ${what}`)
            yield* settled
            if (pinned) yield* update(s1.id, { title: "Mine" }).pipe(Effect.orDie)
            yield* reply("Title: Rest\nDescription: Without A.")
            const calls = (yield* asked).length
            if (how === "deleted") yield* del(s2.id)
            else yield* landsAfter(yield* reload(s2.id), null)
            yield* settled
            const rest = how === "deleted" ? s3 : s2
            assert.deepStrictEqual(
              [yield* fields(s1.id), yield* fields(rest.id), (yield* asked).length],
              [NONE, pinned ? ["Mine", "All four.", true] : ["Rest", "Without A.", false], calls + (pinned ? 0 : 1)],
              what,
            )
          }

        eqReply("Title: Ship sessions\nDescription: Login on sessions.", "Ship sessions", "Login on sessions.")
        eqReply('**Title:** "Ship sessions."\n\n**Description:** Login on sessions.\nThen logout.', "Ship sessions", "Login on sessions. Then logout.")
        eqReply("Description: Login on sessions.\nTitle: Ship sessions", "Ship sessions", "Login on sessions.")
        eqReply("Ship sessions\nLogin on sessions.", "Ship sessions", "Login on sessions.")
        eqReply("Title: Ship sessions", "Ship sessions", null)
        eqReply("", null)
        eqReply("Title: one two three four five six seven eight nine ten eleven twelve thirteen\nDescription: x", null)
        assert.strictEqual(parseStackReply(`Title: T\nDescription: ${"x".repeat(1000)}`)?.description?.length, 401)

        const la = yield* mk("LongA", null, { description: "y".repeat(5000) })
        const lb = yield* mk("LongB", la)
        const rows = yield* (yield* TaskRepo).list({ _tag: "Projectless", profile_id: P })
        const text = stackInput(rows, stackOf(rows, yield* reload(lb.id))?.levels ?? [])
        assert.isTrue(text.includes(`${"y".repeat(1000)}…\n</description>`) && !text.includes("y".repeat(1001)), String(text.length))
      }),
    ),
  )
})
