import { Context, Effect, FileSystem, Layer, Option, Path } from "effect"
import { GUIDE_FILE_MAX, Invalid, languageOf, NotFound } from "@huntaway/contracts"
import type { GuideFile, GuideFileRef, GuideRoot } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import type { StoredSubject } from "./LearningRepo.ts"
import { editPath } from "./text.ts"

// The files a guide's editors show (HE-137, docs/plan/16-learning.md, "Editors and files"): one of the project's
// repository (`repo`, read as it is now) or of the subject's thread's own folder (`work`: what its agent wrote for an
// exercise). Neither is ever written here: what the user types is kept as their own copy in the thread's folder, under
// `edits/<root>/<path>`, which reads in place of the file until they reset it. A path is taken only inside its root,
// symbolic links followed first.

/**
 * The folders a subject's guide reads: its project's repository (null for a subject of no project, HE-135), and its
 * thread's own folder (null once that is gone).
 */
export interface GuideRoots {
  readonly repo: string | null
  readonly work: string | null
}

const invalid = (reason: string) => new Invalid({ field: "file", reason })

/**
 * A file's path as it's taken: parts between `/`, none empty, `.` or `..`, and nothing of a `.git` (the repository's, a
 * submodule's; in any case, as a file system may not tell case apart), as the Code tab's files are.
 */
export const cleanPath = (ref: GuideFileRef): string | null => {
  const parts = ref.path.split("/")
  if (ref.path.includes("\0") || ref.path.includes("\\")) return null
  if (parts.some((p) => p === "" || p === "." || p === "..")) return null
  if (ref.root === "repo" && parts.some((p) => p.toLowerCase() === ".git")) return null
  return parts.join("/")
}

const rootName = (root: GuideRoot) => (root === "repo" ? "the repository" : "the thread's folder")

export interface GuideFilesShape {
  /** The folders a subject's guide reads. `NotFound` for a subject whose project is gone. */
  readonly roots: (subject: StoredSubject) => Effect.Effect<GuideRoots, NotFound>
  /** A file as it is on disk, the user's copy left aside: its text and where it is. What `guide_publish` checks. */
  readonly original: (roots: GuideRoots, ref: GuideFileRef) => Effect.Effect<{ readonly content: string; readonly at: string }, NotFound | Invalid>
  /** A file for an editor: the user's copy if there is one. */
  readonly read: (subject: StoredSubject, ref: GuideFileRef) => Effect.Effect<GuideFile, NotFound | Invalid>
  /** Keeps `content` as the user's copy of a file (none, when it's the file as it is). */
  readonly save: (subject: StoredSubject, ref: GuideFileRef, content: string) => Effect.Effect<GuideFile, NotFound | Invalid>
  /** Drops the user's copy of a file. */
  readonly reset: (subject: StoredSubject, ref: GuideFileRef) => Effect.Effect<GuideFile, NotFound | Invalid>
  /** Whether the user has their own copy of a file. */
  readonly edited: (roots: GuideRoots, ref: GuideFileRef) => Effect.Effect<boolean>
}

export class GuideFiles extends Context.Service<GuideFiles, GuideFilesShape>()("huntaway-server/learning/GuideFiles") {
  static readonly layer = Layer.effect(
    GuideFiles,
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const path = yield* Path.Path
      const dataDir = yield* DataDir
      const projects = yield* ProjectRepo

      const roots: GuideFilesShape["roots"] = Effect.fn("GuideFiles.roots")(function* (subject) {
        const work = subject.task_id === null ? null : dataDir.documents(subject.task_id)
        // A subject of no project has no repository: its guide's files are its thread's own.
        if (subject.project_id === null) return { repo: null, work }
        const project = yield* projects.get(subject.project_id)
        if (Option.isNone(project)) return yield* new NotFound({ what: "project", id: subject.project_id })
        return { repo: project.value.repo_path, work }
      })

      /** A file's text, when it's text and not too long. */
      const textOf = Effect.fnUntraced(function* (at: string, ref: GuideFileRef) {
        const info = yield* fs.stat(at).pipe(Effect.mapError(() => new NotFound({ what: "file", id: `${ref.root}:${ref.path}` })))
        if (info.type !== "File") return yield* invalid(`${ref.root}:${ref.path} isn't a file`)
        if (info.size > BigInt(GUIDE_FILE_MAX)) return yield* invalid(`${ref.root}:${ref.path} is too long for an editor (${info.size} bytes)`)
        const content = yield* fs.readFileString(at).pipe(Effect.mapError(() => new NotFound({ what: "file", id: `${ref.root}:${ref.path}` })))
        if (content.includes("\0")) return yield* invalid(`${ref.root}:${ref.path} isn't a text file`)
        return content
      })

      /** Where a file is, once it's known to be inside its root (symbolic links followed). */
      const locate = Effect.fnUntraced(function* (given: GuideRoots, ref: GuideFileRef) {
        const clean = cleanPath(ref)
        if (clean === null) return yield* invalid(`"${ref.path}" isn't a path inside ${rootName(ref.root)}`)
        const root = ref.root === "repo" ? given.repo : given.work
        if (root === null && ref.root === "repo") {
          return yield* invalid(
            `the subject isn't a part of a project, so there is no repository for ${ref.root}:${ref.path}: an editor's file is one in your folder (work:<path>)`,
          )
        }
        if (root === null) return yield* new NotFound({ what: "file", id: `${ref.root}:${ref.path}` })
        const at = path.join(root, clean)
        const gone = () => new NotFound({ what: "file", id: `${ref.root}:${ref.path}` })
        const realRoot = yield* fs.realPath(root).pipe(Effect.mapError(gone))
        const real = yield* fs.realPath(at).pipe(Effect.mapError(gone))
        if (real !== realRoot && !real.startsWith(`${realRoot}/`)) return yield* invalid(`${ref.root}:${ref.path} leads outside ${rootName(ref.root)}`)
        return { at, clean }
      })

      /** Where the user's copy of a file is kept; null when the thread's folder is gone. */
      const copyOf = (given: GuideRoots, ref: { readonly root: GuideRoot; readonly path: string }) =>
        given.work === null ? null : path.join(given.work, editPath(ref))

      const original: GuideFilesShape["original"] = Effect.fn("GuideFiles.original")(function* (given, ref) {
        const { at } = yield* locate(given, ref)
        return { content: yield* textOf(at, ref), at }
      })

      const edited: GuideFilesShape["edited"] = (given, ref) => {
        const clean = cleanPath(ref)
        const copy = clean === null ? null : copyOf(given, { root: ref.root, path: clean })
        return copy === null ? Effect.succeed(false) : fs.exists(copy).pipe(Effect.orElseSucceed(() => false))
      }

      /** The file as an editor is given it, with `content` (the user's copy, or the file's own). */
      const view = Effect.fnUntraced(function* (ref: GuideFileRef, clean: string, at: string, content: string, isEdited: boolean) {
        const uri = yield* path.toFileUrl(at).pipe(
          Effect.map((u) => u.href),
          Effect.orElseSucceed(() => `file://${at}`),
        )
        const file: GuideFile = { root: ref.root, path: clean, content, edited: isEdited, language: languageOf(clean), uri }
        return file
      })

      const read = Effect.fn("GuideFiles.read")(function* (subject: StoredSubject, ref: GuideFileRef) {
        const given = yield* roots(subject)
        const { at, clean } = yield* locate(given, ref)
        const own = yield* textOf(at, ref)
        const copy = copyOf(given, { root: ref.root, path: clean })
        const mine = copy === null ? null : yield* fs.readFileString(copy).pipe(Effect.orElseSucceed(() => null))
        return yield* view(ref, clean, at, mine ?? own, mine !== null)
      })

      const save = Effect.fn("GuideFiles.save")(function* (subject: StoredSubject, ref: GuideFileRef, content: string) {
        const given = yield* roots(subject)
        const { at, clean } = yield* locate(given, ref)
        const own = yield* textOf(at, ref)
        const copy = copyOf(given, { root: ref.root, path: clean })
        if (copy === null) return yield* invalid("the subject's thread is gone, so there is nowhere to keep your copy")
        if (content.length > GUIDE_FILE_MAX) return yield* invalid(`that's too long to keep (${content.length} characters)`)
        const failed = (e: { readonly message: string }) => invalid(`your copy couldn't be kept: ${e.message}`)
        // The file as it is needs no copy.
        if (content === own) {
          yield* fs.remove(copy, { force: true }).pipe(Effect.mapError(failed))
          return yield* view(ref, clean, at, own, false)
        }
        yield* fs.makeDirectory(path.dirname(copy), { recursive: true }).pipe(Effect.mapError(failed))
        yield* fs.writeFileString(copy, content).pipe(Effect.mapError(failed))
        return yield* view(ref, clean, at, content, true)
      })

      const reset = Effect.fn("GuideFiles.reset")(function* (subject: StoredSubject, ref: GuideFileRef) {
        const given = yield* roots(subject)
        const { at, clean } = yield* locate(given, ref)
        const copy = copyOf(given, { root: ref.root, path: clean })
        if (copy !== null) yield* fs.remove(copy, { force: true }).pipe(Effect.mapError((e) => invalid(`your copy couldn't be dropped: ${e.message}`)))
        return yield* view(ref, clean, at, yield* textOf(at, ref), false)
      })

      return GuideFiles.of({ roots, original, read, save, reset, edited })
    }),
  )
}
