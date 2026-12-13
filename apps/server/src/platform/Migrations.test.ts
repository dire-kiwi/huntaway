import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Ref } from "effect"
import { SqlClient } from "effect/sql"
import { Backup } from "./Backup.ts"
import { Db } from "./Db.ts"
import { migration } from "./migration.ts"
import { loadMigrations, Migrations, runMigrations, type NamedMigration } from "./Migrations.ts"
import { StartupProgress } from "./StartupProgress.ts"

const backups = Ref.makeUnsafe<ReadonlyArray<string>>([])
const FakeBackup = Layer.succeed(Backup, Backup.of({ beforeMigrate: (from, to) => Ref.update(backups, (b) => [...b, `${from}->${to}`]) }))
const TestLive = Layer.mergeAll(Db.layerMemory, FakeBackup, NodeServices.layer)
type Env = Layer.Success<typeof TestLive>
const test = (name: string, f: (sql: (typeof Db.Service)["sql"]) => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () => Effect.flatMap(Db, (db) => Effect.gen(() => f(db.sql))).pipe(Effect.provide(TestLive)))

const tbl = (name: string, t: string, after?: ReadonlyArray<string>): NamedMigration => ({
  ...migration({
    ...(after === undefined ? {} : { after }),
    run: Effect.flatMap(SqlClient.SqlClient, (sql) => sql.unsafe(`CREATE TABLE ${t} (x INTEGER) STRICT`)),
  }),
  name,
})

describe("Migrations", () => {
  test("this build's migrations load and apply to an empty database", function* (sql) {
    const all = yield* loadMigrations
    assert.isTrue(all.length > 0)
    assert.deepStrictEqual(
      yield* runMigrations(all),
      all.map((m) => m.name),
    )
    assert.strictEqual(
      (yield* sql<{ readonly name: string }>`SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('tasks', 'projects', 'profiles')`).length,
      3,
    )
  })

  test("HE-135: learning subjects keep their rows, and may then be of no project, named once among their profile's", function* (sql) {
    const all = yield* loadMigrations
    const mine = "2026-12-01-learning-without-project"
    yield* runMigrations(all.filter((m) => m.name < mine))
    yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', '')`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('p', 'me', 'Roadbook', 'RB', '/r', '/s', '/w', '')`
    yield* sql`INSERT INTO learning_subjects (id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, summary, created_at, updated_at) VALUES ('s', 'me', 'p', 'The language', 'Charts', 'g', 't', 'abc', 'known', '2026', 'Done', '1', '2')`
    yield* sql`INSERT INTO learning_objectives (id, subject_id, number, text, created_at, updated_at) VALUES ('o', 's', 1, 'Read', '', '')`
    yield* sql`INSERT INTO learning_questions (id, subject_id, number, kind, prompt, expected, asked_at) VALUES ('q', 's', 1, 'read', 'What?', 'That', '')`
    yield* runMigrations(all.filter((m) => m.name <= mine))
    assert.deepStrictEqual(yield* sql`SELECT * FROM learning_subjects`, [
      {
        id: "s",
        profile_id: "me",
        project_id: "p",
        name: "The language",
        scope: "Charts",
        guide: "g",
        task_id: "t",
        commit_sha: "abc",
        status: "known",
        known_at: "2026",
        created_at: "1",
        updated_at: "2",
        summary: "Done",
      },
    ])
    assert.deepStrictEqual(yield* sql`SELECT o.id AS o, q.id AS q FROM learning_objectives o, learning_questions q`, [{ o: "o", q: "q" }])
    const add = (id: string, project: string | null, name: string) =>
      sql`INSERT INTO learning_subjects (id, profile_id, project_id, name, created_at, updated_at) VALUES (${id}, 'me', ${project}, ${name}, '', '')`
    yield* add("a", null, "Rocket engines")
    yield* add("b", "p", "Rocket engines")
    assert.strictEqual((yield* Effect.flip(add("c", null, "rocket ENGINES")))._tag, "SqlError")
    assert.strictEqual((yield* Effect.flip(add("d", "p", "the language")))._tag, "SqlError")
    yield* sql`DELETE FROM learning_subjects WHERE id = 's'`
    assert.deepStrictEqual(yield* sql`SELECT id FROM learning_objectives UNION ALL SELECT id FROM learning_questions`, [])
    yield* sql`DELETE FROM projects WHERE id = 'p'`
    assert.deepStrictEqual(yield* sql`SELECT id FROM learning_subjects`, [{ id: "a" }])
  })

  test("runs unrecorded migrations by name, backs up when non-empty, handles out-of-order, newer records, and missing deps", function* (sql) {
    yield* Ref.set(backups, [])
    const [a, b] = [tbl("2026-01-01-a", "a"), tbl("2026-01-02-b", "b", ["2026-01-01-a"])]
    assert.deepStrictEqual([yield* runMigrations([a]), yield* Ref.get(backups)], [["2026-01-01-a"], []])
    assert.deepStrictEqual([yield* runMigrations([a, b]), yield* Ref.get(backups)], [["2026-01-01-a", "2026-01-02-b"], ["2026-01-01-a->2026-01-02-b"]])
    assert.deepStrictEqual([yield* runMigrations([a, b]), (yield* Ref.get(backups)).length], [["2026-01-01-a", "2026-01-02-b"], 1])
    const [earlier, later] = [tbl("2026-01-15-earlier", "earlier"), tbl("2026-02-01-later", "later")]
    yield* runMigrations([a, b, later])
    assert.deepStrictEqual(yield* runMigrations([a, b, earlier, later]), ["2026-01-01-a", "2026-01-02-b", "2026-01-15-earlier", "2026-02-01-later"])
    yield* sql`INSERT INTO migrations (name, applied_at) VALUES ('2099-01-01-newer', '2099-01-01T00:00:00.000Z')`
    assert.strictEqual((yield* runMigrations([tbl("2026-03-01-c", "c", ["2026-02-28-missing"])]).pipe(Effect.flip))._tag, "StartupError")
    assert.include(yield* runMigrations([]), "2099-01-01-newer")
  })

  test("reports each migration as it starts, then the start of the rest (HUNTAWAY_PROGRESS)", function* () {
    const steps = yield* Ref.make<ReadonlyArray<string>>([])
    const record = (step: { readonly step: string; readonly done?: number; readonly total?: number }) =>
      Ref.update(steps, (all) => [...all, `${step.step} ${step.done ?? ""}/${step.total ?? ""}`])
    yield* runMigrations([tbl("2026-03-01-a", "pa"), tbl("2026-03-02-b", "pb")]).pipe(Effect.provideService(StartupProgress, record))
    assert.deepStrictEqual(yield* Ref.get(steps), ["migrate 0/2", "migrate 1/2"])
    yield* Ref.set(steps, [])
    yield* Layer.build(Migrations.layer).pipe(Effect.scoped, Effect.provideService(StartupProgress, record))
    assert.strictEqual((yield* Ref.get(steps)).at(-1), "start /")
  })
})
