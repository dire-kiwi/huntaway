import { Effect, Predicate, Result } from "effect"
import type { FileSystem } from "effect"
import { threadKindOf } from "@huntaway/contracts"
import type { Task, TaskId } from "@huntaway/contracts"

/** The kinds whose agent writes its own folder (`<data dir>/documents/<task id>`) without asking. HE-127: a learning thread's. */
const OWN_FOLDER: ReadonlySet<string> = new Set(["Scratch", "Assistant", "PensRoot", "Pen", "Learning", "Document"])
const WRITES: ReadonlySet<string> = new Set(["Write", "Edit", "MultiEdit", "NotebookEdit"])

/** A path with its symlinks resolved as far as it exists; null for a symlink that leads nowhere, or an error on the way. */
const resolved = (fs: FileSystem.FileSystem, path: string) =>
  Effect.gen(function* () {
    const rest: Array<string> = []
    let existing = path.length > 1 ? path.replace(/\/+$/, "") : path
    while (true) {
      const real = yield* Effect.result(fs.realPath(existing))
      if (Result.isSuccess(real)) return [real.success, ...rest.toReversed()].join("/").replace(/\/+/g, "/")
      // A dangling symlink: writing through it would create its target, wherever that is.
      if (Result.isSuccess(yield* Effect.result(fs.readLink(existing)))) return null
      const cut = existing.lastIndexOf("/")
      if (cut <= 0 || existing === "/") return null
      rest.push(existing.slice(cut + 1))
      existing = existing.slice(0, cut)
    }
  })

/** Whether the call writes the thread's own folder (a labelled task's, a scratch or document thread's, the assistant's workspace). */
export const writesOwnFolder = (
  fs: FileSystem.FileSystem,
  dataDir: { readonly root: string; readonly documents: (task: TaskId) => string },
  task: Task,
  tool: string,
  input: unknown,
) =>
  Effect.gen(function* () {
    const kind = threadKindOf(task)
    if (task.kind !== "task" || !(task.labels.length > 0 || OWN_FOLDER.has(kind._tag)) || !WRITES.has(tool)) return false
    const file = Predicate.isObject(input) ? (input["file_path"] ?? input["notebook_path"]) : undefined
    // A `..`, or a symlink in the folder, could lead back out of it.
    if (typeof file !== "string" || !file.startsWith("/") || file.split("/").includes("..")) return false
    const f = yield* resolved(fs, file)
    if (f === null) return false
    // 6.7: the assistant's workspace is its own too, and its routine threads' (their `work_dir`, in the data folder).
    const workspace =
      (task.task_type === "assistant" || task.task_type === "routine") && task.work_dir !== null
        ? task.work_dir.startsWith("/")
          ? task.work_dir
          : `${dataDir.root}/${task.work_dir}`
        : null
    for (const own of [dataDir.documents(task.id), ...(workspace === null ? [] : [workspace])]) {
      const d = yield* resolved(fs, own)
      if (d !== null && (f === d || f.startsWith(d.endsWith("/") ? d : `${d}/`))) return true
    }
    return false
  })
