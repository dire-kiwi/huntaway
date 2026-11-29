import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Ref } from "effect"
import { SqlClient } from "effect/sql"
import { Backup } from "./Backup.ts"
import { Db } from "./Db.ts"
import { migration } from "./migration.ts"
import { loadMigrations, Migrations, runMigrations } from "./Migrations.ts"
import type { NamedMigration } from "./Migrations.ts"
import { StartupProgress } from "./StartupProgress.ts"

const backups = Ref.makeUnsafe<ReadonlyArray<string>>([])
const FakeBackup = Layer.succeed(Backup, Backup.of({ beforeMigrate: (from, to) => Ref.update(backups, (b) => [...b, `${from}->${to}`]) }))
const TestLive = Layer.mergeAll(Db.layerMemory, FakeBackup, NodeServices.layer)

const named = (name: string, sqlText: string, after?: ReadonlyArray<string>): NamedMigration => ({
  ...migration({
    ...(after === undefined ? {} : { after }),
    run: Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient
      yield* sql.unsafe(sqlText)
    }),
  }),
  name,
})

describe("Migrations", () => {
  it.effect("this build's migrations load and apply to an empty database", () =>
    Effect.gen(function* () {
      const all = yield* loadMigrations
      assert.isTrue(all.length > 0)
      const applied = yield* runMigrations(all)
      assert.deepStrictEqual(
        applied,
        all.map((m) => m.name),
      )
      const sql = (yield* Db).sql
      const tables = yield* sql<{ readonly name: string }>`SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('tasks', 'projects', 'profiles')`
      assert.strictEqual(tables.length, 3)
    }).pipe(Effect.provide(TestLive)),
  )

  it.effect("HE-135: learning subjects keep their rows, and may then be of no project, named once among their profile's", () =>
    Effect.gen(function* () {
      const all = yield* loadMigrations
      const mine = "2026-12-01-learning-without-project"
      yield* runMigrations(all.filter((m) => m.name < mine))
      const sql = (yield* Db).sql
      yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', '')`
      yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
        VALUES ('p', 'me', 'Roadbook', 'RB', '/r', '/s', '/w', '')`
      yield* sql`INSERT INTO learning_subjects (id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, summary, created_at, updated_at)
        VALUES ('s', 'me', 'p', 'The language', 'Charts', 'g', 't', 'abc', 'known', '2026', 'Done', '1', '2')`
      yield* sql`INSERT INTO learning_objectives (id, subject_id, number, text, created_at, updated_at) VALUES ('o', 's', 1, 'Read', '', '')`
      yield* sql`INSERT INTO learning_questions (id, subject_id, number, kind, prompt, expected, asked_at) VALUES ('q', 's', 1, 'read', 'What?', 'That', '')`
      yield* runMigrations(all.filter((m) => m.name <= mine))
      // The subject is as it was, with its objective and its question.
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
      // One of no project; its name once among its profile's of none, and a project's may share it.
      const add = (id: string, project: string | null, name: string) =>
        sql`INSERT INTO learning_subjects (id, profile_id, project_id, name, created_at, updated_at) VALUES (${id}, 'me', ${project}, ${name}, '', '')`
      yield* add("a", null, "Rocket engines")
      yield* add("b", "p", "Rocket engines")
      assert.strictEqual((yield* Effect.flip(add("c", null, "rocket ENGINES")))._tag, "SqlError")
      assert.strictEqual((yield* Effect.flip(add("d", "p", "the language")))._tag, "SqlError")
      // Its rows still go with their subject, and a project's subjects with the project.
      yield* sql`DELETE FROM learning_subjects WHERE id = 's'`
      assert.deepStrictEqual(yield* sql`SELECT id FROM learning_objectives UNION ALL SELECT id FROM learning_questions`, [])
      yield* sql`DELETE FROM projects WHERE id = 'p'`
      assert.deepStrictEqual(yield* sql`SELECT id FROM learning_subjects`, [{ id: "a" }])
    }).pipe(Effect.provide(TestLive)),
  )

  it.effect("runs only what is not recorded, by name; backs up first when the database has data", () =>
    Effect.gen(function* () {
      yield* Ref.set(backups, [])
      const a = named("2026-01-01-a", "CREATE TABLE a (x INTEGER) STRICT")
      const b = named("2026-01-02-b", "CREATE TABLE b (x INTEGER) STRICT", ["2026-01-01-a"])
      assert.deepStrictEqual(yield* runMigrations([a]), ["2026-01-01-a"])
      assert.deepStrictEqual(yield* Ref.get(backups), [])
      assert.deepStrictEqual(yield* runMigrations([a, b]), ["2026-01-01-a", "2026-01-02-b"])
      assert.deepStrictEqual(yield* Ref.get(backups), ["2026-01-01-a->2026-01-02-b"])
      // Again: nothing to do, no backup.
      assert.deepStrictEqual(yield* runMigrations([a, b]), ["2026-01-01-a", "2026-01-02-b"])
      assert.strictEqual((yield* Ref.get(backups)).length, 1)
    }).pipe(Effect.provide(TestLive)),
  )

  it.effect("reports each migration as it starts, then the start of the rest (HUNTAWAY_PROGRESS)", () =>
    Effect.gen(function* () {
      const steps = yield* Ref.make<ReadonlyArray<string>>([])
      const record = (step: { readonly step: string; readonly done?: number; readonly total?: number }) =>
        Ref.update(steps, (all) => [...all, `${step.step} ${step.done ?? ""}/${step.total ?? ""}`])
      const a = named("2026-03-01-a", "CREATE TABLE pa (x INTEGER) STRICT")
      const b = named("2026-03-02-b", "CREATE TABLE pb (x INTEGER) STRICT")
      yield* runMigrations([a, b]).pipe(Effect.provideService(StartupProgress, record))
      assert.deepStrictEqual(yield* Ref.get(steps), ["migrate 0/2", "migrate 1/2"])
      yield* Ref.set(steps, [])
      yield* Layer.build(Migrations.layer).pipe(Effect.scoped, Effect.provideService(StartupProgress, record))
      assert.strictEqual((yield* Ref.get(steps)).at(-1), "start /")
    }).pipe(Effect.provide(TestLive)),
  )

  it.effect("a migration merged later with an earlier name still runs (the old numbered scheme skipped it)", () =>
    Effect.gen(function* () {
      const later = named("2026-02-01-later", "CREATE TABLE later (x INTEGER) STRICT")
      const earlier = named("2026-01-15-earlier", "CREATE TABLE earlier (x INTEGER) STRICT")
      yield* runMigrations([later])
      assert.deepStrictEqual(yield* runMigrations([earlier, later]), ["2026-01-15-earlier", "2026-02-01-later"])
    }).pipe(Effect.provide(TestLive)),
  )

  it.effect("leaves a newer build's records alone, and refuses an `after` it doesn't have", () =>
    Effect.gen(function* () {
      const sql = (yield* Db).sql
      yield* runMigrations([])
      yield* sql`INSERT INTO migrations (name, applied_at) VALUES ('2099-01-01-newer', '2099-01-01T00:00:00.000Z')`
      const c = named("2026-03-01-c", "CREATE TABLE c (x INTEGER) STRICT", ["2026-02-28-missing"])
      const error = yield* runMigrations([c]).pipe(Effect.flip)
      assert.strictEqual(error._tag, "StartupError")
      assert.deepStrictEqual(yield* runMigrations([]), ["2099-01-01-newer"])
    }).pipe(Effect.provide(TestLive)),
  )
})
