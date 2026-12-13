import { existsSync, mkdirSync, utimesSync, writeFileSync } from "node:fs"
import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, Layer } from "effect"
import type { Scope } from "effect"
import { TestClock } from "effect/testing"
import { TaskId } from "@huntaway/contracts"
import type { DocumentLabel, Task } from "@huntaway/contracts"
import { TestBoard, TestPlatform } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TurnHooks } from "../runs/TurnHooks.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import { TaskDocumentRepo } from "./TaskDocumentRepo.ts"
import { DOCUMENT_FILE, MAX_SIZE, TaskDocuments } from "./TaskDocuments.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const board = TestBoard()
const alone = TaskDocuments.layer.pipe(
  Layer.provideMerge(Layer.mergeAll(TaskDocumentRepo.layer, Threads.layer)),
  Layer.provideMerge(Layer.mergeAll(ThreadStore.layer, TaskRepo.layer, AgentConfigRepo.layer)),
  Layer.provideMerge(TestPlatform()),
)
type BoardR = Layer.Success<typeof board> | Scope.Scope
const docTest = <A, E>(name: string, body: Effect.Effect<A, E, BoardR>) => it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(board)))

const taskWith = (labels: ReadonlyArray<DocumentLabel>) =>
  Effect.gen(function* () {
    const [profiles, projects, dataDir] = [yield* Profiles, yield* Projects, yield* DataDir]
    const profile = (yield* profiles.list)[0] ?? (yield* profiles.create({ name: "p" }))
    const repo = `${dataDir.root}/web`
    mkdirSync(repo, { recursive: true })
    const project =
      (yield* projects.list(profile.id, false))[0] ??
      (yield* projects.create({ profile_id: profile.id, name: "Web", repo_path: repo, key: "WEB", base_branch: null, use_worktrees: false }))
    return yield* (yield* Tasks).create({ project_id: project.id, title: "A task", labels }, Actor.board)
  }).pipe(Effect.orDie)

const write = (file: string, text: string, secs: number) => {
  mkdirSync(file.slice(0, file.lastIndexOf("/")), { recursive: true })
  writeFileSync(file, text)
  utimesSync(file, 1_000_000 + secs, 1_000_000 + secs)
}

const fileOf = (task: Task, label: DocumentLabel) => Effect.map(TaskDocuments, (d) => `${d.folder(task.id)}/${DOCUMENT_FILE[label]}`)

const labelled = (task: TaskId) =>
  Effect.flatMap(Db, ({ sql }) =>
    sql<{
      label: string
      version: number
      content: string
      open: number
    }>`SELECT label, version, content, open FROM documents WHERE task_id = ${task} ORDER BY label, version`.pipe(
      Effect.map((rows) => rows.map((r) => [r.label, r.version, r.content, r.open === 1] as const)),
      Effect.orDie,
    ),
  )

const versions = (task: TaskId) => Effect.map(labelled(task), (rows) => rows.map(([, v, c, o]) => [v, c, o] as const))

describe("TaskDocuments", () => {
  docTest(
    "follows files across turns, tracks per-label versions, skips unlabelled/oversized files, and ignores run turn hooks",
    Effect.gen(function* () {
      const [documents, hooks] = [yield* TaskDocuments, yield* TurnHooks]
      const task = yield* taskWith(["diagram"])
      const file = yield* fileOf(task, "diagram")
      assert.isTrue(file.endsWith("/diagram.mmd"))
      yield* documents.follow(task.id)
      yield* documents.turnEnded(task.id)
      eq(yield* versions(task.id), [])

      write(file, "flowchart LR\n  a", 1)
      yield* documents.follow(task.id)
      write(file, "flowchart LR\n  a --> b", 2)
      yield* documents.follow(task.id)
      eq(yield* versions(task.id), [[1, "flowchart LR\n  a --> b", true]])
      assert.notStrictEqual((yield* (yield* TaskRepo).get(task.id))?.document_at ?? null, null)
      yield* documents.turnEnded(task.id)
      eq(yield* versions(task.id), [[1, "flowchart LR\n  a --> b", false]])
      yield* documents.turnEnded(task.id)
      write(file, "flowchart LR\n  a --> c", 3)
      yield* documents.turnEnded(task.id)
      eq(yield* versions(task.id), [
        [1, "flowchart LR\n  a --> b", false],
        [2, "flowchart LR\n  a --> c", false],
      ])
      write(file, "flowchart LR\n  a --> d", 4)
      yield* hooks.toolDone(task.id)
      yield* hooks.turnEnded(task.id)
      assert.strictEqual((yield* versions(task.id)).length, 2)

      const code = yield* taskWith([])
      write(`${documents.folder(code.id)}/plan.html`, "<h1>Plan</h1>", 1)
      yield* documents.turnEnded(code.id)
      eq(yield* versions(code.id), [])

      const multi = yield* taskWith(["diagram", "plan"])
      eq(multi.labels, ["plan", "diagram"])
      const plan = yield* fileOf(multi, "plan")
      write(plan, "<h1>Plan</h1>", 1)
      write(yield* fileOf(multi, "diagram"), "flowchart LR", 1)
      yield* documents.follow(multi.id)
      eq(yield* labelled(multi.id), [
        ["diagram", 1, "flowchart LR", true],
        ["plan", 1, "<h1>Plan</h1>", true],
      ])
      yield* documents.turnEnded(multi.id)
      write(plan, "<h1>Plan 2</h1>", 2)
      yield* documents.follow(multi.id)
      yield* (yield* Tasks).change(multi.id, () => ({ labels: ["diagram"] }), Actor.board).pipe(Effect.orDie)
      write(plan, "<h1>Plan 3</h1>", 3)
      yield* documents.turnEnded(multi.id)
      eq(yield* labelled(multi.id), [
        ["diagram", 1, "flowchart LR", false],
        ["plan", 1, "<h1>Plan</h1>", false],
        ["plan", 2, "<h1>Plan 2</h1>", false],
      ])

      const big = yield* taskWith(["artifact"])
      write(yield* fileOf(big, "artifact"), "x".repeat(MAX_SIZE + 1), 1)
      yield* documents.follow(big.id)
      yield* documents.turnEnded(big.id)
      const notices = (yield* (yield* ThreadStore).entries(big.id)).flatMap((e) => (e.item.type === "notice" ? [e.item.text] : []))
      eq([yield* versions(big.id), notices], [[], ["artifact.html is over 5 MB, so this version isn't kept"]])
    }),
  )

  docTest(
    "tasks.document: versions, errors, removal, and sweep",
    Effect.gen(function* () {
      const documents = yield* TaskDocuments
      const task = yield* taskWith(["plan", "diagram"])
      const plan = yield* fileOf(task, "plan")
      eq(yield* documents.get(task.id), { label: "plan", file: plan, versions: [], version: null, content: null })
      write(plan, "<h1>One</h1>", 1)
      yield* documents.turnEnded(task.id)
      write(plan, "<h1>Two</h1>", 2)
      yield* documents.follow(task.id)
      const latest = yield* documents.get(task.id)
      eq(
        [latest.version, latest.content, latest.versions.map((v) => [v.version, v.open, v.size])],
        [
          2,
          "<h1>Two</h1>",
          [
            [1, false, 12],
            [2, true, 12],
          ],
        ],
      )
      eq(
        [
          (yield* documents.get(task.id, "plan", 1)).content,
          yield* documents.get(task.id, "diagram").pipe(Effect.map((d) => [d.label, d.version])),
          (yield* documents.get(task.id, "plan", 3).pipe(Effect.flip))._tag,
          (yield* documents.get(TaskId.make("nope")).pipe(Effect.flip))._tag,
        ],
        ["<h1>One</h1>", ["diagram", null], "VersionNotFound", "TaskNotFound"],
      )

      const other = yield* taskWith(["plan"])
      write(yield* fileOf(other, "plan"), "<h1>Two</h1>", 1)
      yield* documents.removed(task.id)
      eq([existsSync(documents.folder(task.id)), existsSync(documents.folder(other.id))], [false, true])
      write(`${documents.folder(TaskId.make("gone"))}/plan.html`, "<h1>Gone</h1>", 1)
      yield* documents.sweep
      eq([existsSync(documents.folder(TaskId.make("gone"))), existsSync(documents.folder(other.id))], [false, true])
    }),
  )

  it.effect("a daily document keeps one version a day, also across turns", () =>
    Effect.gen(function* () {
      const [documents, { sql }] = [yield* TaskDocuments, yield* Db]
      const [task, ts] = [TaskId.make("assistant"), "2026-11-12T00:00:00.000Z"]
      yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('p', 'p', ${ts})`.pipe(Effect.orDie)
      yield* sql`INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at) VALUES (${task}, 'p', 'Assistant', 'in_progress', ${ts}, ${ts}, ${ts})`.pipe(
        Effect.orDie,
      )
      const file = `${documents.folder(task)}/brief.html`
      const day = DateTime.makeUnsafe("2026-11-12T12:00:00Z")
      yield* TestClock.setTime(DateTime.toEpochMillis(day))
      const writeAt = (text: string, secs: number) => {
        const t = DateTime.toEpochMillis(day) / 1000 + secs
        write(file, text, 0)
        utimesSync(file, t, t)
      }
      const keep = documents.keepFile(task, "brief", file, { endOfTurn: true, daily: true })
      writeAt("<p>one</p>", 0)
      assert.isTrue(yield* keep)
      writeAt("<p>two</p>", 60)
      assert.isTrue(yield* keep)
      eq(yield* versions(task), [[1, "<p>two</p>", false]])
      yield* TestClock.adjust("1 day")
      assert.isFalse(yield* keep)
      writeAt("<p>two</p>", 86400 + 60)
      assert.isTrue(yield* keep)
      eq(yield* versions(task), [
        [1, "<p>two</p>", false],
        [2, "<p>two</p>", false],
      ])
    }).pipe(Effect.scoped, Effect.provide(alone)),
  )
})
