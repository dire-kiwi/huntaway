import { chmodSync, existsSync, mkdirSync, readdirSync, renameSync, statSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Layer, Ref } from "effect"
import type { Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { TestPlatform } from "@huntaway/testing"
import { TaskId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Leftovers } from "./Leftovers.ts"
import { fnv1a, folder, inMemory, REMOVING, rootIn, TaskTmp } from "./TaskTmp.ts"
import type { TaskTmpOptions } from "./TaskTmp.ts"
import { AT, deq, eq, isFalse, isNull, isTrue, newTask, setTask, uuid } from "./tests/helpers.ts"
import type { TaskStub } from "./tests/helpers.ts"

const layer = (options: TaskTmpOptions = {}) =>
  Layer.effect(TaskTmp, TaskTmp.make(options)).pipe(Layer.provideMerge(Leftovers.layer), Layer.provideMerge(TestPlatform()))
type Env = TaskTmp | SqlClient.SqlClient | SecureRandom.SecureRandom | DataDir | Scope.Scope
const test =
  (name: string, options: TaskTmpOptions = {}) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(layer(options))))
const ensureDir = (t: TaskStub) => Effect.flatMap(TaskTmp, (tmp) => Effect.map(tmp.ensure(t), (d) => d ?? ""))
const sync = (t: TaskStub) => Effect.flatMap(TaskTmp, (tmp) => Effect.andThen(tmp.changed(t), tmp.idle))
const touch = (dir: string, file = "x") => {
  mkdirSync(dir, { recursive: true })
  writeFileSync(`${dir}/${file}`, "x")
}
const bytes = (s: string) => new TextEncoder().encode(s)
const isDir = (p: string) => {
  try {
    return statSync(p).isDirectory()
  } catch {
    return false
  }
}

describe("TaskTmp", () => {
  it.effect("the path leaves room for sockets in it and root is per data dir and stable", () =>
    Effect.gen(function* () {
      const d = `${rootIn("/var/tmp", "/home/someone-with-a-long-name/.local/share/issue-agent")}/${folder(yield* uuid)}`
      eq(d.length, "/var/tmp/ha-0123abcd/0123456789ab".length, d)
      isTrue(d.length + "/ia-ui-check-XXXXXX".length + "/org.chromium.Chromium.XXXXXX/SingletonSocket".length <= 100)
      eq(fnv1a(bytes("/home/me/.local/share/huntaway")), fnv1a(bytes("/home/me/.local/share/huntaway")))
      assert.notStrictEqual(fnv1a(bytes("/home/me/.local/share/huntaway")), fnv1a(bytes("/tmp/ia-test-x")))
      eq(fnv1a(bytes("")), 0xcbf29ce484222325n)
    }).pipe(Effect.provide(SecureRandom.layerWebCrypto)),
  )

  it("tells folders in memory from those on disk by the mount they're on", () => {
    const arch = "/dev/mapper/root / btrfs rw 0 0\ntmpfs /tmp tmpfs rw,nosuid,nodev 0 0\ntmpfs /run tmpfs rw 0 0\n"
    deq([inMemory(arch, "/tmp"), inMemory(arch, "/tmp/x"), inMemory(arch, "/var/tmp"), inMemory(arch, "/tmpx")], [true, true, false, false])
    isFalse(inMemory("/dev/sda1 / ext4 rw 0 0\n", "/tmp"))
    isTrue(inMemory("tmpfs / tmpfs rw 0 0\n", "/var/tmp"))
    isFalse(inMemory(`${arch}/dev/sdb1 /tmp ext4 rw 0 0\n`, "/tmp"))
    isFalse(inMemory("", "/tmp"))
  })

  test("folders in the old root go as their tasks finish, and nothing new is made there")(
    Effect.gen(function* () {
      const [tmp, open, done, moved] = [yield* TaskTmp, yield* newTask(), yield* newTask(), yield* newTask()]
      const old = tmp.roots[1] ?? assert.fail("no old root")
      for (const t of [open, done, moved]) touch(`${old}/${folder(t.id)}`)
      chmodSync(old, 0o700)
      const d = yield* ensureDir(moved)
      eq(d, `${tmp.root}/${folder(moved.id)}`)
      yield* setTask(done.id, { status: "done" })
      eq(yield* tmp.sweep, 1)
      deq(readdirSync(old).toSorted(), [open, moved].map((t) => folder(t.id)).toSorted())
      yield* setTask(moved.id, { status: "done" })
      yield* sync({ ...moved, status: "done" })
      deq([existsSync(d), readdirSync(old)], [false, [folder(open.id)]])
    }),
  )

  test("removes folders when done and idle, on delete, or once shared-prefix tasks are all done")(
    Effect.gen(function* () {
      const [tmp, sql, t] = [yield* TaskTmp, yield* SqlClient.SqlClient, yield* newTask()]
      const d = yield* ensureDir(t)
      touch(`${d}/ia-test-1/repo`)
      yield* setTask(t.id, { running: true, status: "done" })
      yield* sync({ ...t, status: "done" })
      isTrue(existsSync(d))
      eq(yield* tmp.sweep, 0)
      yield* setTask(t.id, { running: false })
      yield* sync({ ...t, status: "done" })
      deq(readdirSync(tmp.root), [])
      yield* setTask(t.id, { status: "in_progress" })
      eq(yield* tmp.ensure(t), d)
      yield* sync(t)
      isTrue(existsSync(d))
      const a = yield* newTask()
      const b = yield* newTask(`${a.id.slice(0, 14)}${(yield* uuid).slice(14)}`)
      const shared = yield* tmp.ensure(a)
      assert.isNotNull(shared)
      eq(yield* tmp.ensure(b), shared)
      yield* setTask(a.id, { status: "done" })
      eq(yield* tmp.sweep, 0)
      yield* setTask(b.id, { status: "done" })
      eq(yield* tmp.sweep, 1)
      isFalse(existsSync(shared ?? ""))
      const gone = yield* newTask()
      const goneDir = yield* ensureDir(gone)
      writeFileSync(`${goneDir}/x`, "x")
      yield* sql`DELETE FROM tasks WHERE id = ${gone.id}`.pipe(Effect.orDie)
      yield* tmp.deleted(gone.id)
      yield* tmp.idle
      isTrue(existsSync(d) && !existsSync(goneDir))
      eq(readdirSync(tmp.root).length, 1)
    }),
  )

  test("a review thread uses its task's folder and its run ending takes it")(
    Effect.gen(function* () {
      const [tmp, sql, t] = [yield* TaskTmp, yield* SqlClient.SqlClient, yield* newTask()]
      const r: TaskStub = { id: TaskId.make(yield* uuid), kind: "review", parent_id: t.id, status: "in_progress" }
      eq(tmp.dir(r), tmp.dir(t))
      eq(tmp.dir(t), `${tmp.root}/${t.id.replaceAll("-", "").slice(0, 12)}`)
      yield* sql`INSERT INTO tasks ${sql.insert({ id: r.id, profile_id: "p", kind: "review", parent_id: t.id, title: "Review", status: "in_progress", running: 1, last_activity_at: AT, created_at: AT, updated_at: AT })}`.pipe(
        Effect.orDie,
      )
      const d = yield* ensureDir(r)
      eq(d, tmp.dir(t))
      yield* setTask(t.id, { status: "done" })
      eq(yield* tmp.sweep, 0)
      yield* setTask(r.id, { running: false })
      yield* sync(r)
      isFalse(existsSync(d))
    }),
  )

  test("sweeps done, deleted and read-only folders, skipping non-task entries")(
    Effect.gen(function* () {
      const [tmp, open, done, ro] = [yield* TaskTmp, yield* newTask(), yield* newTask(), yield* newTask()]
      const [openDir, doneDir, roDir] = [yield* ensureDir(open), yield* ensureDir(done), yield* ensureDir(ro)]
      yield* setTask(done.id, { status: "done" })
      touch(`${roDir}/mod/pkg`, "f")
      for (const p of ["mod/pkg", "mod"]) chmodSync(`${roDir}/${p}`, 0o555)
      yield* setTask(ro.id, { status: "done" })
      const [deleted, unfinished, elsewhere] = [`${tmp.root}/${folder(yield* uuid)}`, `${tmp.root}/${REMOVING}x-1`, `${(yield* DataDir).root}/elsewhere`]
      mkdirSync(deleted, { recursive: true })
      mkdirSync(`${unfinished}/y`, { recursive: true })
      touch(`${elsewhere}/docs`, "important.txt")
      mkdirSync(`${tmp.root}/notes`)
      symlinkSync(elsewhere, `${tmp.root}/${folder(yield* uuid)}`)
      eq(yield* tmp.sweep, 3)
      deq([existsSync(openDir), existsSync(doneDir), existsSync(roDir), existsSync(deleted), existsSync(unfinished)], [true, false, false, false, false])
      isTrue(isDir(`${tmp.root}/notes`) && existsSync(`${elsewhere}/docs/important.txt`))
    }),
  )

  test("nothing is removed through a root that isn't ours alone")(
    Effect.gen(function* () {
      const [tmp, t] = [yield* TaskTmp, yield* newTask()]
      yield* setTask(t.id, { status: "done" })
      const elsewhere = `${(yield* DataDir).root}/elsewhere`
      for (const d of [folder(t.id), folder(yield* uuid), `${REMOVING}x`, "docs"]) touch(`${elsewhere}/${d}`, "important.txt")
      symlinkSync(elsewhere, tmp.root)
      eq(yield* tmp.sweep, 0)
      isFalse(yield* tmp.remove(folder(t.id)))
      eq(readdirSync(elsewhere).length, 4)
      isNull(yield* tmp.ensure(yield* newTask()))
      unlinkSync(tmp.root)
      renameSync(elsewhere, tmp.root)
      chmodSync(tmp.root, 0o777)
      eq(yield* tmp.sweep, 0)
      eq(readdirSync(tmp.root).length, 4)
      isNull(yield* tmp.ensure(yield* newTask()))
      chmodSync(tmp.root, 0o700)
      eq(yield* tmp.sweep, 2)
      isTrue(existsSync(`${tmp.root}/docs/important.txt`))
    }),
  )

  it.effect("a run starting as the folder goes keeps its own", () =>
    Effect.gen(function* () {
      const hook = yield* Ref.make<Effect.Effect<void>>(Effect.void)
      const started = yield* Deferred.make<string | null>()
      yield* Effect.gen(function* () {
        const [tmp, sql, t] = [yield* TaskTmp, yield* SqlClient.SqlClient, yield* newTask()]
        yield* tmp.ensure(t)
        yield* setTask(t.id, { status: "done" })
        const start = Effect.gen(function* () {
          yield* setTask(t.id, { running: true })
          const d = yield* tmp.ensure(t)
          if (d !== null) writeFileSync(`${d}/work`, "x")
          yield* Deferred.succeed(started, d)
        })
        yield* Ref.set(
          hook,
          Effect.asVoid(Effect.andThen(Ref.set(hook, Effect.void), Effect.forkDetach(Effect.provideService(start, SqlClient.SqlClient, sql)))),
        )
        eq(yield* tmp.sweep, 1)
        eq(yield* Deferred.await(started), tmp.dir(t))
        isTrue(existsSync(`${tmp.dir(t)}/work`))
        eq(yield* tmp.sweep, 0)
        isTrue(existsSync(`${tmp.dir(t)}/work`))
      }).pipe(Effect.scoped, Effect.provide(layer({ onRemovable: Effect.flatten(Ref.get(hook)) })))
    }),
  )
})
