import { Context, DateTime, Effect, FileSystem, Layer, Option, Ref, Schema, Semaphore, Stream } from "effect"
import { DocumentLabel, TaskId } from "@huntaway/contracts"
import type { Task, TaskDocument, Timestamp } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { TaskDocumentRepo } from "./TaskDocumentRepo.ts"

export const MAX_SIZE = 5 << 20
export const DOCUMENT_FILE: { readonly [L in DocumentLabel]: string } = { plan: "plan.html", artifact: "artifact.html", diagram: "diagram.mmd" }

export const labelsOf = (task: Pick<Task, "kind" | "labels">): ReadonlyArray<DocumentLabel> =>
  task.kind === "task" ? DocumentLabel.literals.filter((l) => task.labels.includes(l)) : []

export const localDay = (at: DateTime.DateTime): string => {
  const p = DateTime.toParts(DateTime.setZone(at, DateTime.zoneMakeLocal()))
  return `${p.year}-${String(p.month).padStart(2, "0")}-${String(p.day).padStart(2, "0")}`
}

export interface KeepOptions {
  readonly endOfTurn: boolean
  readonly daily?: boolean | undefined
}

export class VersionNotFound extends Schema.TaggedError<VersionNotFound, { readonly brand: unique symbol }>()("VersionNotFound", {
  id: Schema.String,
  version: Schema.Int,
}) {}

export class TaskDocuments extends Context.Service<TaskDocuments>()("huntaway-server/docs/TaskDocuments", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* TaskDocumentRepo
    const tasks = yield* TaskRepo
    const threads = yield* Threads
    const events = yield* Events
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const seen = yield* Ref.make<ReadonlyMap<string, string>>(new Map())
    const one = yield* Semaphore.make(1)
    const folder = (task: TaskId) => dataDir.documents(task)

    const keepOne = Effect.fnUntraced(function* (task: TaskId, label: string, file: string, options: KeepOptions) {
      const daily = options.daily === true
      const info = Option.getOrUndefined(yield* Effect.option(fs.stat(file)))
      const size = info === undefined ? null : Number(info.size)
      const modified = info === undefined ? null : Option.getOrNull(info.mtime)
      const stamp = info === undefined ? null : `${size}:${modified?.getTime() ?? ""}`
      const key = `${task}\u0000${label}`
      const before = yield* Ref.getAndUpdate(seen, (all) => {
        const next = new Map(all)
        if (stamp === null) next.delete(key)
        else next.set(key, stamp)
        return next
      })
      if (stamp !== null && before.get(key) === stamp && !options.endOfTurn) return false
      let text: string | null = null
      if (size !== null && size > MAX_SIZE) {
        if (options.endOfTurn) {
          yield* threads
            .notice(task, "warning", `${file.slice(file.lastIndexOf("/") + 1)} is over ${MAX_SIZE >> 20} MB, so this version isn't kept`)
            .pipe(Effect.ignore)
        }
      } else if (size !== null) text = yield* fs.readFileString(file).pipe(Effect.orElseSucceed(() => null))
      if (text === null) return false
      const at = yield* nowTimestamp
      const today = localDay(yield* DateTime.now)
      return yield* db.tx(
        Effect.gen(function* () {
          if (!(yield* tasks.exists(task))) return false
          const latest = yield* repo.latest(task, label)
          const open = latest !== null && (latest.open || (daily && localDay(DateTime.makeUnsafe(latest.created_at)) === today))
          const writtenToday = daily && modified !== null && localDay(DateTime.makeUnsafe(modified)) === today
          if (latest !== null && latest.content === text && (open || !writtenToday)) return false
          if (latest !== null && open) yield* repo.update(task, label, latest.version, text, !options.endOfTurn, at)
          else yield* repo.insert(task, label, latest === null ? 1 : latest.version + 1, text, !options.endOfTurn, at)
          return true
        }),
      )
    })

    const touched = (task: TaskId, at: Timestamp) =>
      db.tx(
        Effect.gen(function* () {
          yield* tasks.write(task, { document_at: at }, at)
          const after = yield* tasks.get(task)
          if (after !== null) yield* events.emit({ type: "task", task: after })
        }),
      )

    const keep = (task: TaskId, endOfTurn: boolean) =>
      Effect.gen(function* () {
        const t = yield* tasks.get(task)
        if (t === null) return
        let changed = false
        for (const label of labelsOf(t)) changed = (yield* keepOne(task, label, `${folder(task)}/${DOCUMENT_FILE[label]}`, { endOfTurn })) || changed
        if (endOfTurn) yield* repo.close(task)
        if (changed) yield* touched(task, yield* nowTimestamp)
      }).pipe(Semaphore.withPermits(one, 1))

    const removed = Effect.fn("TaskDocuments.removed")(function* (task: TaskId) {
      yield* Ref.update(seen, (all) => new Map([...all].filter(([k]) => !k.startsWith(`${task}\u0000`))))
      yield* fs
        .remove(folder(task), { recursive: true, force: true })
        .pipe(Effect.catch((e) => Effect.logWarning(`task=${task} removing the task's document folder failed: ${e.message}`)))
    })

    return {
      folder,
      follow: (task: TaskId) => keep(task, false).pipe(Effect.withSpan("TaskDocuments.follow")),
      turnEnded: (task: TaskId) => keep(task, true).pipe(Effect.withSpan("TaskDocuments.turnEnded")),
      keepFile: (task: TaskId, label: string, file: string, options: KeepOptions) => keepOne(task, label, file, options).pipe(Semaphore.withPermits(one, 1)),
      get: Effect.fn("TaskDocuments.get")(function* (id: TaskId, asked?: DocumentLabel, askedVersion?: number) {
        const task = yield* tasks.get(id)
        if (task === null) return yield* new TaskNotFound({ id })
        const label = asked ?? labelsOf(task)[0] ?? "plan"
        const versions = yield* repo.versions(id, label)
        const version = askedVersion ?? versions.at(-1)?.version ?? null
        const content = version === null ? null : yield* repo.content(id, label, version)
        if (askedVersion !== undefined && content === null) return yield* new VersionNotFound({ id, version: askedVersion })
        return { label, file: `${folder(id)}/${DOCUMENT_FILE[label]}`, versions, version: content === null ? null : version, content } satisfies TaskDocument
      }),
      removed,
      sweep: Effect.gen(function* () {
        const names = yield* fs.readDirectory(`${dataDir.root}/documents`).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
        for (const name of names) if (!(yield* tasks.exists(name))) yield* removed(TaskId.make(name))
      }).pipe(Effect.withSpan("TaskDocuments.sweep")),
    }
  }),
}) {
  static readonly layer = Layer.effect(TaskDocuments, TaskDocuments.make)

  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      const documents = yield* TaskDocuments
      const watching = yield* (yield* Events).watch(undefined)
      yield* watching.live.pipe(
        Stream.runForEach((e) => (e.type === "task_deleted" ? documents.removed(e.id) : e.type === "project_deleted" ? documents.sweep : Effect.void)),
        Effect.forkScoped,
      )
    }),
  )
}
