import { Context, DateTime, Effect, FiberSet, FileSystem, HashMap, Layer, Option, Ref, Result, Schema } from "effect"
import { Conflict, Invalid, NotFound, Unavailable } from "@huntaway/contracts"
import type { MemoryCommit, MemoryDiff, MemoryFileContent, MemoryOverview, MemoryWrite, Task, TaskId } from "@huntaway/contracts"
import { ContextStatsRepo } from "../agents/ContextStatsRepo.ts"
import { pendingRewind } from "../git/checkpoints/conversation.ts"
import { DataDir } from "../platform/DataDir.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { Proc } from "../platform/Proc.ts"
import {
  memory as memoryPrompt,
  memoryNotLoaded,
  memoryUpdate,
  MEMORY_CAP,
  MEMORY_CAP_BYTES,
  MEMORY_FILE,
  notesBefore,
  notesIndex,
  USER_FILE,
} from "../prompts/memory.ts"
import type { MemoryChange, MemoryFacts, MemoryFile, Note, NoteLoaded } from "../prompts/memory.ts"
import { checkRev, dayIn, IMPORT_PROMPT, loaded, LOG_FORMAT, logName, MAX_FILE, memoryFile, parseLog, withWeekday } from "./memory/text.ts"
import { MAX_NOTES_LOADED, notesNamed } from "./memory/notes.ts"
import { makeWorkspace } from "./memory/workspace.ts"

type Seen = { readonly _tag: "Opened"; readonly content: string | null } | { readonly _tag: "Any" }

interface Told {
  readonly session: string | null
  readonly at: number
  readonly day: string
  readonly files: ReadonlyMap<string, MemoryFile>
  readonly index: string
  readonly notes: ReadonlyMap<string, MemoryFile>
}

export interface MemoryRun {
  readonly thread: Task
  readonly compact: boolean
  readonly message?: string | undefined
}

export interface MemoryForRun {
  readonly system: string
  readonly update: string
  readonly told: Effect.Effect<void>
}

const filesOf = (t: MemoryFacts): ReadonlyArray<readonly [string, MemoryFile]> => [
  [USER_FILE, t.user],
  [MEMORY_FILE, t.memory],
  [t.yesterdayLog.rel, t.yesterdayLog.file],
  [t.todayLog.rel, t.todayLog.file],
]

const sameFile = (a: MemoryFile, b: MemoryFile) =>
  a._tag === "Shown" && b._tag === "Shown" ? a.shown === b.shown && a.cut === b.cut && a.total === b.total : a._tag === b._tag

export const memoryChanges = (before: ReadonlyMap<string, MemoryFile>, now: MemoryFacts): ReadonlyMap<string, MemoryChange> => {
  const out = new Map<string, MemoryChange>()
  for (const [rel, f] of filesOf(now)) {
    const was = before.get(rel)
    if (was !== undefined && sameFile(was, f)) continue
    const appended =
      was?._tag === "Shown" && f._tag === "Shown" && !was.cut && !f.cut && was.shown.endsWith("\n") && f.shown.startsWith(was.shown)
        ? f.shown.slice(was.shown.length)
        : null
    out.set(rel, appended !== null && appended.trim() !== "" ? { _tag: "Added", added: appended } : { _tag: "Whole", file: f })
  }
  return out
}

export const notesFor = (
  notes: ReadonlyArray<{ readonly note: Note; readonly body: string }>,
  message: string,
  had: ReadonlyMap<string, MemoryFile>,
): readonly [ReadonlyArray<NoteLoaded>, ReadonlyArray<Note>] => {
  const named = new Set(
    notesNamed(
      notes.map((n) => n.note),
      message,
    ).map((n) => n.rel),
  )
  const due: Array<NoteLoaded> = []
  for (const { note, body } of notes) {
    const file = memoryFile(body, false, MEMORY_CAP, MEMORY_CAP_BYTES)
    const was = had.get(note.rel)
    if (was !== undefined ? !sameFile(was, file) : named.has(note.rel)) due.push({ note, file })
  }
  return [due.slice(0, MAX_NOTES_LOADED), due.slice(MAX_NOTES_LOADED).flatMap((n) => (named.has(n.note.rel) ? [n.note] : []))]
}

const rev = (r: string) => Effect.fromResult(Result.mapError(checkRev(r), (reason) => new Invalid({ field: "rev", reason })))
const ImportedFrom = Schema.fromJsonString(Schema.Struct({ from: Schema.String }))
const utf8 = new TextEncoder()

export class Memory extends Context.Service<Memory>()("huntaway-server/assistant/Memory", {
  make: Effect.gen(function* () {
    const dataDir = yield* DataDir
    const contextStats = yield* ContextStatsRepo
    const toldBy = yield* Ref.make(HashMap.empty<TaskId, Told>())
    const locks = yield* KeyedLock
    const fs = yield* FileSystem.FileSystem
    const ws = makeWorkspace({ fs, proc: yield* Proc })
    const background = yield* FiberSet.make()
    const zone = Option.getOrElse(yield* Effect.serviceOption(DateTime.CurrentTimeZone), DateTime.zoneMakeLocal)
    const today = Effect.map(DateTime.now, (now) => dayIn(now, zone))
    const locked = (dir: string) => locks.withLock(["workspace", dir])
    const importedFrom = yield* fs.readFileString(`${dataDir.root}/import.json`).pipe(
      Effect.flatMap(Schema.decodeEffect(ImportedFrom)),
      Effect.map((r) => r.from),
      Effect.option,
    )

    const checked = Effect.fn("Memory.checked")(function* (assistant: Task) {
      if (assistant.kind !== "task" || assistant.task_type !== "assistant")
        return yield* new Unavailable({ what: "assistant workspace", reason: `${assistant.id} isn't an assistant` })
      const own = `assistants/${assistant.id}`
      const inOldFolder = Option.isSome(importedFrom) && assistant.work_dir === `${importedFrom.value}/${own}`
      if (assistant.work_dir !== own && assistant.work_dir !== `${dataDir.root}/${own}` && !inOldFolder) {
        return yield* new Unavailable({
          what: "assistant workspace",
          reason: `the assistant's folder isn't its own workspace ("${assistant.work_dir ?? ""}")`,
        })
      }
      let dir = inOldFolder ? importedFrom.value : dataDir.root
      for (const part of ["assistants", assistant.id]) {
        dir = `${dir}/${part}`
        yield* ws.realDir(dir)
      }
      return dir
    })

    const ensure = Effect.fn("Memory.ensure")(function* (dir: string) {
      yield* ws.seed(dir).pipe(Effect.mapError((e) => new Unavailable({ what: "assistant memory", reason: `making the memory files in ${dir}: ${e.message}` })))
      if (yield* ws.isRepo(dir)) return yield* Effect.void
      if (Option.isSome(yield* ws.lstat(`${dir}.git`)))
        return yield* new Unavailable({ what: "assistant memory", reason: `${dir}.git isn't a folder of its own, so the workspace has no history` })
      return yield* Effect.gen(function* () {
        if (yield* ws.isRepo(dir)) return
        yield* ws.gitOk(dir, "Assistant", ["init", "-q"])
        yield* ws.commitAllLocked(dir, "Assistant", "Start the assistant's memory")
      }).pipe(locked(dir))
    })

    const forRun = Effect.fn("Memory.forRun")(function* (assistant: Task, run: MemoryRun | null): Effect.fn.Return<MemoryForRun> {
      const dir = yield* Effect.result(checked(assistant))
      if (Result.isFailure(dir)) {
        yield* Effect.logWarning(`task=${assistant.id} the assistant's memory: ${dir.failure.reason}`)
        return { system: memoryNotLoaded(dir.failure.reason), update: "", told: Effect.void }
      }
      yield* ensure(dir.success).pipe(Effect.catch((e) => Effect.logWarning(`task=${assistant.id} setting up the assistant's memory: ${e.reason}`)))
      const at = yield* DateTime.now
      const day = dayIn(at, zone)
      const [, , y, t] = loaded(day)
      const readFile = (rel: string, tail: boolean) =>
        Effect.map(ws.readForPrompt(dir.success, rel), (text) => memoryFile(text, tail, MEMORY_CAP, MEMORY_CAP_BYTES))
      const notes = yield* ws.readNotes(dir.success)
      const facts: MemoryFacts = {
        dir: dir.success,
        today: withWeekday(day),
        user: yield* readFile(USER_FILE, false),
        memory: yield* readFile(MEMORY_FILE, false),
        yesterdayLog: { rel: y, file: yield* readFile(y, true) },
        todayLog: { rel: t, file: yield* readFile(t, true) },
        notes: notes.map((n) => n.note),
      }
      const system = memoryPrompt(facts)
      if (run === null || run.compact) return { system, update: "", told: Effect.void }
      const { thread } = run
      const session = thread.session_id
      const index = notesIndex(facts.notes)
      let update = ""
      let notesHad: ReadonlyMap<string, MemoryFile> = new Map()
      if (session !== null) {
        const was = Option.getOrUndefined(HashMap.get(yield* Ref.get(toldBy), thread.id))
        const compacted = yield* contextStats.lastCompaction(thread.id)
        const unsure =
          was === undefined ||
          (was.session !== null && was.session !== session) ||
          was.day !== day ||
          pendingRewind(thread) !== null ||
          (compacted !== null && DateTime.toEpochMillis(DateTime.makeUnsafe(compacted)) > was.at)
        update = memoryUpdate(facts, unsure ? null : memoryChanges(was.files, facts), !unsure && was.index !== index)
        if (!unsure) notesHad = was.notes
      }
      const [loadedNotes, more] = notesFor(notes, run.message ?? "", notesHad)
      update += notesBefore(loadedNotes, more)
      const toldNotes = new Map(notesHad)
      for (const n of loadedNotes) toldNotes.set(n.note.rel, n.file)
      const told: Told = { session, at: DateTime.toEpochMillis(at), day, files: new Map(filesOf(facts)), index, notes: toldNotes }
      return { system, update, told: Ref.update(toldBy, HashMap.set(thread.id, told)) }
    })

    const commitAll = Effect.fn("Memory.commitAll")(function* (dir: string) {
      return (yield* ws.isRepo(dir)) ? yield* ws.commitAllLocked(dir, "Assistant", null).pipe(locked(dir)) : null
    })

    const turnEnded = Effect.fn("Memory.turnEnded")(function* (assistant: Task) {
      const dir = yield* Effect.result(checked(assistant))
      if (Result.isFailure(dir)) return yield* Effect.logWarning(`task=${assistant.id} not committing the assistant's memory: ${dir.failure.reason}`)
      return yield* FiberSet.run(
        background,
        commitAll(dir.success).pipe(Effect.catch((e) => Effect.logWarning(`task=${assistant.id} committing the assistant's memory: ${e.reason}`))),
      ).pipe(Effect.asVoid)
    })

    const overview = Effect.fn("Memory.overview")(function* (task: TaskId, dir: string): Effect.fn.Return<MemoryOverview, Unavailable> {
      const day = yield* today
      return {
        task_id: task,
        dir,
        cap: MEMORY_CAP,
        cap_bytes: MEMORY_CAP_BYTES,
        today: logName(day),
        history: yield* ws.isRepo(dir),
        files: yield* ws.list(dir, day),
        import_prompt: IMPORT_PROMPT,
      }
    })

    const atRev = Effect.fnUntraced(function* (dir: string, r: string, rel: string) {
      const o = yield* ws.git(dir, "User", ["show", "--no-textconv", `${r}:${rel}`])
      return o.ok ? o.stdout : yield* new NotFound({ what: "file", id: `${rel} in ${r}` })
    })

    const read = Effect.fn("Memory.read")(function* (
      dir: string,
      rel: string,
      at: string | null,
    ): Effect.fn.Return<MemoryFileContent, NotFound | Invalid | Unavailable> {
      const path = yield* ws.resolve(dir, rel)
      const content = at !== null && at !== "" ? yield* atRev(dir, yield* rev(at), rel) : yield* ws.readText(path, rel)
      return { path: rel, content, rev: at === "" ? null : at }
    })

    const put = (dir: string, path: string, rel: string, content: string, seen: Seen, force: boolean, message: string) =>
      Effect.gen(function* () {
        const now = Option.isSome(yield* ws.lstat(path)) ? yield* ws.readText(path, rel) : null
        const sawNow = seen._tag === "Opened" && seen.content === now
        if (!force && seen._tag === "Opened" && !sawNow)
          return yield* new Conflict({ reason: "changed_meanwhile", detail: `${rel} changed since you opened it` })
        if (now !== null && now !== content) {
          yield* ws.commitFileLocked(dir, "Assistant", rel, `Update ${rel}`)
          if ((yield* ws.isRepo(dir)) && !(yield* ws.inHistory(dir, rel)) && !sawNow) {
            return yield* new Conflict({
              reason: "changed_meanwhile",
              detail:
                `${rel} isn't kept in the memory's history (its .gitignore leaves it out), so what it says now couldn't be ` +
                "restored, and that isn't what you opened: load it again first",
            })
          }
        }
        yield* ws.writeFile(dir, path, rel, content)
        return yield* ws.commitFileLocked(dir, "User", rel, message)
      }).pipe(locked(dir))

    const write = Effect.fn("Memory.write")(function* (
      dir: string,
      rel: string,
      content: string,
      expected: string | null,
      force: boolean,
    ): Effect.fn.Return<MemoryWrite, NotFound | Invalid | Conflict | Unavailable> {
      const path = yield* ws.resolve(dir, rel)
      if (utf8.encode(content).length > MAX_FILE) return yield* new Invalid({ field: "content", reason: "that's too big for a memory file" })
      return { path: rel, content, commit: yield* put(dir, path, rel, content, { _tag: "Opened", content: expected }, force, `Edit ${rel}`) }
    })

    const history = Effect.fn("Memory.history")(function* (
      dir: string,
      rel: string | null,
    ): Effect.fn.Return<ReadonlyArray<MemoryCommit>, Invalid | Unavailable> {
      const args = ["log", "-n", "200", "--no-textconv", "--no-ext-diff", LOG_FORMAT, "--name-only"]
      if (rel !== null && rel !== "") {
        yield* ws.resolve(dir, rel)
        args.push("--follow", "--", rel)
      }
      const o = yield* ws.git(dir, "User", args)
      return parseLog(o.ok ? o.stdout : "")
    })

    const diff = Effect.fn("Memory.diff")(function* (
      dir: string,
      r: string,
      rel: string | null,
    ): Effect.fn.Return<MemoryDiff, NotFound | Invalid | Unavailable> {
      const checkedRev = yield* rev(r)
      const args = ["show", "--format=", "--no-color", "--no-ext-diff", "--no-textconv", checkedRev]
      if (rel !== null && rel !== "") {
        yield* ws.resolve(dir, rel)
        args.push("--", rel)
      }
      const o = yield* ws.git(dir, "User", args)
      return o.ok ? { rev: checkedRev, diff: o.stdout } : yield* new NotFound({ what: "commit", id: checkedRev })
    })

    const restore = Effect.fn("Memory.restore")(function* (
      dir: string,
      rel: string,
      r: string,
    ): Effect.fn.Return<MemoryWrite, NotFound | Invalid | Conflict | Unavailable> {
      const path = yield* ws.resolve(dir, rel)
      const checkedRev = yield* rev(r)
      const content = yield* atRev(dir, checkedRev, rel)
      const commit = yield* put(dir, path, rel, content, { _tag: "Any" }, true, `Restore ${rel} as it was in ${checkedRev.slice(0, 7)}`)
      return { path: rel, content, commit }
    })

    const change = Effect.fn("Memory.change")(function* (dir: string, rel: string, message: string, edit: (now: string) => string) {
      const path = yield* ws.resolve(dir, rel)
      return yield* Effect.gen(function* () {
        const now = Option.isSome(yield* ws.lstat(path)) ? yield* ws.readText(path, rel) : null
        if (now !== null) yield* ws.commitFileLocked(dir, "Assistant", rel, `Update ${rel}`)
        const content = edit(now ?? "")
        yield* ws.writeFile(dir, path, rel, content)
        return [content, yield* ws.commitFileLocked(dir, "User", rel, message)] as const
      }).pipe(locked(dir))
    })

    return {
      checked,
      ensure,
      forRun,
      turnEnded,
      commitAll,
      overview,
      read,
      write,
      history,
      diff,
      restore,
      change,
      today,
      idle: FiberSet.awaitEmpty(background),
    }
  }),
}) {
  static readonly layer = Layer.effect(Memory, Memory.make)
}
