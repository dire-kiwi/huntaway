import { Context, Effect, FiberSet, FileSystem, Layer, Schedule, Schema, Semaphore } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import type { Task, TaskId } from "@huntaway/contracts"
import { NullableText, rowsOf } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { foldersIn, Leftovers, within } from "./Leftovers.ts"

export const SWEEP = "10 minutes"
export const REMOVING = ".removing-"

export const fnv1a = (bytes: Uint8Array): bigint => {
  let h = 0xcbf29ce484222325n
  for (const b of bytes) h = ((h ^ BigInt(b)) * 0x100000001b3n) & 0xffffffffffffffffn
  return h
}

export const rootIn = (temp: string, data: string): string => {
  const h = Number(fnv1a(new TextEncoder().encode(data)) & 0xffffffffn)
  return `${temp === "/" ? "" : temp}/ha-${h.toString(16).padStart(8, "0")}`
}

export const DISK_TEMP = "/var/tmp"

/** Whether files in `dir` are held in memory, from the text of `/proc/self/mounts`. */
export const inMemory = (mounts: string, dir: string): boolean => {
  let [at, type] = ["", ""]
  for (const line of mounts.split("\n")) {
    const [, on, fsType] = line.split(" ")
    if (on !== undefined && fsType !== undefined && on.length >= at.length && within(dir, [on])) [at, type] = [on, fsType]
  }
  return type === "tmpfs" || type === "ramfs"
}

export const folder = (id: string): string =>
  Array.from(id)
    .filter((c) => /^[A-Za-z0-9]$/.test(c))
    .slice(0, 12)
    .join("")
export const owner = (task: Pick<Task, "id" | "kind" | "parent_id">): TaskId => (task.kind === "review" && task.parent_id !== null ? task.parent_id : task.id)
const oursByName = (name: string): boolean => name.startsWith(REMOVING) || (name.length === 12 && /^[0-9a-f]+$/.test(name))

const readFolderTasks = rowsOf(
  Schema.Struct({ id: Schema.String, status: Schema.String, running: Schema.Int, reviewing: Schema.Int, worktree_path: NullableText }),
)
export interface TaskTmpOptions {
  readonly onRemovable?: Effect.Effect<void>
}

export class TaskTmp extends Context.Service<TaskTmp>()("huntaway-server/tasks/TaskTmp", {
  make: (options: TaskTmpOptions = {}) =>
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const dataDir = yield* DataDir
      const fs = yield* FileSystem.FileSystem
      const sql = yield* SqlClient.SqlClient
      const random = yield* SecureRandom.SecureRandom
      const leftovers = yield* Leftovers
      const lock = yield* Semaphore.make(1)
      const background = yield* FiberSet.make()
      const me = process.geteuid?.() ?? -1

      // On disk when `/tmp` is in memory. A `$TMPDIR` that names another folder is kept.
      const onDisk =
        config.tmpDir === "/tmp" &&
        (yield* Effect.all([fs.readFileString("/proc/self/mounts"), fs.realPath(DISK_TEMP), fs.access(DISK_TEMP, { writable: true })], { concurrency: 1 }).pipe(
          Effect.map(([mounts, disk]) => inMemory(mounts, "/tmp") && !inMemory(mounts, disk)),
          Effect.orElseSucceed(() => false),
        ))
      const root = config.taskTmpRoot ?? rootIn(onDisk ? DISK_TEMP : config.tmpDir, dataDir.root)
      // Folders made before they moved to disk: nothing new goes there, and they're removed as their tasks finish.
      const roots = [...new Set([root, rootIn(config.tmpDir, dataDir.root)])]
      const dirs = (task: Pick<Task, "id" | "kind" | "parent_id">) => roots.map((r) => `${r}/${folder(owner(task))}`)
      const dir = (task: Pick<Task, "id" | "kind" | "parent_id">) => `${root}/${folder(owner(task))}`
      const rootProblem = (base: string): Effect.Effect<string | null> =>
        fs.lstat(base).pipe(
          Effect.map((m) =>
            m.type !== "Directory" || m.uid._tag === "None" || m.uid.value !== me || (m.mode & 0o022) !== 0
              ? `${base} isn't a folder of this user's that only they can write to`
              : null,
          ),
          Effect.catch((e) => Effect.succeed(e.message)),
        )
      const exists = (p: string) => fs.exists(p).pipe(Effect.orElseSucceed(() => false))
      const tasksOf = (name: string) =>
        readFolderTasks(sql`SELECT t.id, t.status, t.running, t.worktree_path,
          EXISTS (SELECT 1 FROM tasks r WHERE r.parent_id = t.id AND r.kind = 'review' AND r.running = 1) AS reviewing
        FROM tasks t WHERE t.kind != 'review' AND substr(replace(t.id, '-', ''), 1, 12) = ${name}`)

      const removable = (name: string) =>
        tasksOf(name).pipe(
          Effect.map((tasks) => tasks.every((t) => t.status === "done" && t.running === 0 && t.reviewing === 0)),
          Effect.catchCause((cause) => Effect.as(Effect.logWarning(`folder ${name}: reading the tasks of a temp folder`, cause), false)),
        )

      const take = (base: string, name: string) =>
        Effect.gen(function* () {
          const problem = yield* rootProblem(base)
          if (problem !== null) {
            yield* Effect.logWarning(`not removing anything from the tasks' temp folders: ${problem}`)
            return null
          }
          const from = `${base}/${name}`
          const isDir = yield* fs.lstat(from).pipe(
            Effect.map((m) => m.type === "Directory"),
            Effect.orElseSucceed(() => false),
          )
          if (!isDir || !(yield* removable(name))) return null
          if (options.onRemovable !== undefined) yield* options.onRemovable
          const away = `${base}/${REMOVING}${name}-${yield* random.uuidV4()}`
          const was = yield* leftovers.variants(from)
          const renamed = yield* fs.rename(from, away).pipe(
            Effect.as(true),
            Effect.orElseSucceed(() => false),
          )
          return renamed ? { away, from: was } : null
        }).pipe(Semaphore.withPermits(lock, 1))

      const writable = (d: string): Effect.Effect<void> =>
        Effect.gen(function* () {
          yield* fs.chmod(d, 0o700).pipe(Effect.ignore)
          const entries = yield* fs.readDirectoryEntries(d).pipe(Effect.orElseSucceed(() => []))
          yield* Effect.forEach(
            entries.filter((e) => e.type === "Directory"),
            (e) => writable(`${d}/${e.name}`),
            { concurrency: 1, discard: true },
          )
        })

      const removeAll = (d: string) =>
        fs.remove(d, { recursive: true }).pipe(
          Effect.catch(() =>
            Effect.gen(function* () {
              if (!(yield* exists(d))) return
              yield* writable(d)
              yield* fs.remove(d, { recursive: true })
            }),
          ),
        )

      const removeIn = Effect.fn("TaskTmp.remove")(function* (base: string, name: string) {
        const taken = yield* take(base, name)
        if (taken === null) return false
        const { away, from } = taken
        yield* Effect.gen(function* () {
          const worktrees = (yield* tasksOf(name)).flatMap((t) => (t.worktree_path !== null ? [t.worktree_path] : []))
          yield* leftovers.stopTask({ tmp: [...from, away], worktrees, data_dir: dataDir.root, tmp_roots: roots }, `folder ${name}`)
        }).pipe(Effect.catchCause((cause) => Effect.logWarning(`folder ${name}: stopping what the task left running`, cause)))
        yield* removeAll(away).pipe(
          Effect.andThen(Effect.logInfo(`folder ${name}: removed a task's temp folder`)),
          Effect.catchCause((cause) => Effect.logWarning(`folder ${name}: removing a task's temp folder`, cause)),
        )
        return true
      })
      const remove = (name: string) =>
        Effect.gen(function* () {
          let removed = false
          for (const r of roots) if (yield* exists(`${r}/${name}`)) removed = (yield* removeIn(r, name)) || removed
          return removed
        })

      const stopOrphans = Effect.gen(function* () {
        const bases = (yield* Effect.forEach(roots, leftovers.variants, { concurrency: 1 })).flat()
        const procs = yield* leftovers.list
        if (procs === null) return
        for (const name of foldersIn(procs, bases)) {
          if ((yield* Effect.forEach(roots, (r) => exists(`${r}/${name}`), { concurrency: 1 })).includes(true)) continue
          const tasks = yield* tasksOf(name).pipe(Effect.orElseSucceed(() => null))
          if (tasks === null || !tasks.every((t) => t.status === "done" && t.running === 0)) continue
          yield* leftovers.stopTask({ tmp: bases.map((x) => `${x}/${name}`), worktrees: [], data_dir: dataDir.root, tmp_roots: roots }, `folder ${name} (gone)`)
        }
      })

      return {
        root,
        roots,
        dir,
        dirs,
        ensure: Effect.fn("TaskTmp.ensure")(function* (task: Pick<Task, "id" | "kind" | "parent_id">) {
          const d = dir(task)
          return yield* Effect.gen(function* () {
            yield* fs.makeDirectory(root, { recursive: true, mode: 0o700 }).pipe(Effect.mapError((e) => e.message))
            const problem = yield* rootProblem(root)
            if (problem !== null) return yield* Effect.fail(problem)
            yield* fs.makeDirectory(d, { recursive: true, mode: 0o700 }).pipe(Effect.mapError((e) => e.message))
            return d
          }).pipe(
            Semaphore.withPermits(lock, 1),
            Effect.catch((reason) => Effect.as(Effect.logWarning(`task ${task.id}: couldn't set up the task's temp folder ${d}: ${reason}`), null)),
          )
        }),
        changed: Effect.fn("TaskTmp.changed")(function* (task: Pick<Task, "id" | "kind" | "parent_id" | "status">) {
          if (task.kind === "task" && task.status !== "done") return
          yield* FiberSet.run(background, remove(folder(owner(task))))
        }),
        idle: FiberSet.awaitEmpty(background),
        deleted: Effect.fn("TaskTmp.deleted")(function* (id: TaskId) {
          yield* FiberSet.run(background, remove(folder(id)))
        }),
        remove,
        sweep: Effect.gen(function* () {
          let n = 0
          for (const base of roots) {
            if (!(yield* exists(base))) continue
            const problem = yield* rootProblem(base)
            if (problem !== null) {
              yield* Effect.logWarning(`not sweeping the tasks' temp folders: ${problem}`)
              continue
            }
            const entries = yield* fs.readDirectoryEntries(base).pipe(Effect.orElseSucceed(() => []))
            for (const e of entries) {
              if (e.type !== "Directory" || !oursByName(e.name)) continue
              if (e.name.startsWith(REMOVING)) yield* removeAll(`${base}/${e.name}`).pipe(Effect.ignore)
              else if (yield* removeIn(base, e.name)) n++
            }
          }
          yield* stopOrphans.pipe(Effect.catchCause((cause) => Effect.logWarning("stopping what done tasks left running", cause)))
          return n
        }).pipe(Effect.withSpan("TaskTmp.sweep")),
      }
    }).pipe(Effect.annotateLogs({ module: "task-tmp" })),
}) {
  static readonly layer = Layer.effect(this, this.make())
  static readonly sweeper = Layer.effectDiscard(
    Effect.flatMap(TaskTmp, (tmp) =>
      tmp.sweep.pipe(
        Effect.tap((n) => (n > 0 ? Effect.logInfo(`removed ${n} done or deleted tasks' temp folders`) : Effect.void)),
        Effect.catchCause((cause) => Effect.logWarning("sweeping the tasks' temp folders", cause)),
        Effect.annotateLogs({ module: "task-tmp" }),
        Effect.repeat(Schedule.spaced(SWEEP)),
        Effect.forkScoped,
      ),
    ),
  )
}
