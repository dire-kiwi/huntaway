import { Effect, Option, Result } from "effect"
import type { FileSystem, PlatformError } from "effect"
import { Invalid, NotFound, Unavailable } from "@huntaway/contracts"
import type { MemoryFileInfo } from "@huntaway/contracts"
import type { ProcShape } from "../../platform/Proc.ts"
import { LOG_DIR } from "../../prompts/memory.ts"
import type { Note } from "../../prompts/memory.ts"
import { MAX_NOTES, mayBeNote, parseNote } from "./notes.ts"
import {
  BRIEF_FILE,
  BRIEF_ITEMS_FILE,
  changedMessage,
  charCount,
  compareFiles,
  gitlinks,
  kindOf,
  loaded,
  MAX_COMMITTED,
  MAX_DEPTH,
  MAX_FILE,
  MAX_LISTED,
  MAX_WALKED,
  pathNames,
  SEEDS,
  whoNameEmail,
} from "./text.ts"
import type { Who } from "./text.ts"

export interface WorkspaceDeps {
  readonly fs: FileSystem.FileSystem
  readonly proc: ProcShape
}

export interface GitOut {
  readonly ok: boolean
  readonly stdout: string
  readonly stderr: string
}

export const gitDir = (dir: string): string => `${dir.replace(/\/+$/u, "")}.git`

const parentOf = (path: string) => path.slice(0, Math.max(path.lastIndexOf("/"), 1))
const UNSET = [
  "GIT_CONFIG",
  "GIT_CONFIG_PARAMETERS",
  "GIT_CONFIG_COUNT",
  "GIT_INDEX_FILE",
  "GIT_COMMON_DIR",
  "GIT_OBJECT_DIRECTORY",
  "GIT_ALTERNATE_OBJECT_DIRECTORIES",
  "GIT_EXTERNAL_DIFF",
]
const FIXED = [
  "-c",
  "commit.gpgsign=false",
  "-c",
  "core.hooksPath=/dev/null",
  "-c",
  "core.quotepath=false",
  "-c",
  "core.fsmonitor=false",
  "-c",
  "maintenance.autoDetach=false",
  "-c",
  "gc.autoDetach=false",
]
const alreadyThere = (e: PlatformError.PlatformError) => e.reason._tag === "AlreadyExists"
const failed = (what: string) => (e: { readonly message: string }) => new Unavailable({ what: "assistant memory", reason: `${what}: ${e.message}` })
const utf8 = new TextDecoder("utf-8", { fatal: true })
const encoder = new TextEncoder()

export const makeWorkspace = ({ fs, proc }: WorkspaceDeps) => {
  const git = Effect.fnUntraced(function* (dir: string, who: Who, args: ReadonlyArray<string>, stdin?: string): Effect.fn.Return<GitOut, Unavailable> {
    const [name, email] = whoNameEmail(who)
    const env: Record<string, string | undefined> = Object.assign(Object.fromEntries(UNSET.map((k) => [k, undefined])), {
      GIT_TERMINAL_PROMPT: "0",
      GIT_LITERAL_PATHSPECS: "1",
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_DIR: gitDir(dir),
      GIT_WORK_TREE: dir,
      GIT_CEILING_DIRECTORIES: parentOf(dir),
      GIT_AUTHOR_NAME: name,
      GIT_AUTHOR_EMAIL: email,
      GIT_COMMITTER_NAME: name,
      GIT_COMMITTER_EMAIL: email,
    })
    const out = yield* proc
      .run("git", ["-C", dir, ...FIXED, ...args], { env, timeout: "2 minutes", ...(stdin === undefined ? {} : { stdin }) })
      .pipe(Effect.mapError((e) => new Unavailable({ what: "git", reason: `running git: ${e.reason}` })))
    return { ok: out.code === 0, stdout: out.stdout, stderr: out.stderr }
  })

  const gitOk = Effect.fnUntraced(function* (dir: string, who: Who, args: ReadonlyArray<string>, stdin?: string) {
    const o = yield* git(dir, who, args, stdin)
    return o.ok ? o.stdout : yield* new Unavailable({ what: "git", reason: `git ${args[0] ?? ""} failed: ${o.stderr.trim()}` })
  })

  const lstat = (path: string) => Effect.option(fs.lstat(path))
  const isRealDir = (path: string) => Effect.map(lstat(path), (m) => Option.isSome(m) && m.value.type === "Directory")
  const isRepo = (dir: string) => isRealDir(gitDir(dir))
  const tooBig = (dir: string, rel: string) =>
    Effect.map(lstat(`${dir}/${rel}`), (m) => Option.isSome(m) && m.value.type === "File" && Number(m.value.size) > MAX_COMMITTED)

  const realDir = Effect.fnUntraced(function* (dir: string) {
    yield* fs.makeDirectory(dir).pipe(Effect.catch((e) => (alreadyThere(e) ? Effect.void : Effect.fail(failed(`making ${dir}`)(e)))))
    if (yield* isRealDir(dir)) return yield* Effect.void
    return yield* new Unavailable({
      what: "assistant workspace",
      reason: `${dir} isn't a folder of its own (it's a symlink or a file), so the assistant's memory isn't used`,
    })
  })

  const seed = Effect.fnUntraced(function* (dir: string) {
    yield* fs.makeDirectory(`${dir}/${LOG_DIR}`).pipe(Effect.catchIf(alreadyThere, () => Effect.void))
    for (const [name, text] of SEEDS) {
      const path = `${dir}/${name}`
      if (Option.isSome(yield* lstat(path))) continue
      yield* fs.writeFileString(path, text, { flag: "wx" }).pipe(Effect.catchIf(alreadyThere, () => Effect.void))
    }
  })

  const readPlain = Effect.fnUntraced(function* (path: string) {
    const meta = yield* lstat(path)
    if (Option.isNone(meta) || meta.value.type !== "File") return Option.none<Uint8Array>()
    return yield* Effect.scoped(
      Effect.gen(function* () {
        const file = yield* fs.open(path, { flag: "r", noFollow: true })
        const info = yield* file.stat
        if (info.type !== "File") return Option.none<Uint8Array>()
        return Option.some(Option.getOrElse(yield* file.readAlloc(Number(info.size)), () => new Uint8Array()))
      }),
    ).pipe(Effect.orElseSucceed(() => Option.none<Uint8Array>()))
  })

  const resolve = Effect.fnUntraced(function* (dir: string, rel: string) {
    const names = pathNames(rel)
    if (Result.isFailure(names)) return yield* new Invalid({ field: "path", reason: names.failure })
    let out = dir
    for (const name of names.success) {
      out = `${out}/${name}`
      const meta = yield* lstat(out)
      if (Option.isSome(meta) && meta.value.type === "SymbolicLink")
        return yield* new Invalid({ field: "path", reason: `"${rel}" goes through a symlink, which may lead out of the workspace` })
    }
    return out
  })

  const readForPrompt = Effect.fnUntraced(function* (dir: string, rel: string) {
    const path = yield* Effect.option(resolve(dir, rel))
    if (Option.isNone(path)) return null
    const bytes = yield* readPlain(path.value)
    return Option.isSome(bytes) ? new TextDecoder().decode(bytes.value) : null
  })

  const readNotes = Effect.fnUntraced(function* (dir: string) {
    const folder = `${dir}/${LOG_DIR}`
    const out: Array<{ readonly note: Note; readonly body: string }> = []
    if (!(yield* isRealDir(folder))) return out
    const names = (yield* fs.readDirectory(folder).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))).filter(mayBeNote).toSorted()
    for (const name of names.slice(0, MAX_LISTED)) {
      if (out.length >= MAX_NOTES) break
      const meta = yield* lstat(`${folder}/${name}`)
      if (Option.isNone(meta) || meta.value.type !== "File" || Number(meta.value.size) > MAX_FILE) continue
      const rel = `${LOG_DIR}/${name}`
      const text = yield* readForPrompt(dir, rel)
      const parsed = text === null ? null : parseNote(rel, text)
      if (parsed !== null) out.push(parsed)
    }
    return out
  })

  const readText = Effect.fnUntraced(function* (path: string, rel: string) {
    const meta = yield* lstat(path)
    if (Option.isNone(meta)) return yield* new NotFound({ what: "file", id: rel })
    if (meta.value.type !== "File") return yield* new Invalid({ field: "path", reason: `${rel} isn't a file` })
    if (Number(meta.value.size) > MAX_FILE) return yield* new Invalid({ field: "path", reason: `${rel} is too big to open here` })
    const bytes = yield* readPlain(path)
    if (Option.isNone(bytes)) return yield* new Unavailable({ what: "assistant memory", reason: `reading ${rel}: it isn't a regular file` })
    const text = Result.try({ try: () => utf8.decode(bytes.value), catch: () => `${rel} isn't a text file` })
    return Result.isSuccess(text) ? text.success : yield* new Invalid({ field: "path", reason: text.failure })
  })

  const writeFile = Effect.fnUntraced(function* (dir: string, path: string, rel: string, content: string) {
    yield* fs.makeDirectory(parentOf(path), { recursive: true }).pipe(Effect.mapError(failed(`making the folder for ${rel}`)))
    yield* resolve(dir, rel)
    yield* Effect.scoped(Effect.flatMap(fs.open(path, { flag: "w", mode: 0o644, noFollow: true }), (file) => file.writeAll(encoder.encode(content)))).pipe(
      Effect.mapError((e) => new Invalid({ field: "path", reason: `writing ${rel}: ${e.message}` })),
    )
  })

  const dropGitlinks = Effect.fnUntraced(function* (dir: string, who: Who) {
    const links = gitlinks(yield* gitOk(dir, who, ["ls-files", "-s", "-z"]))
    if (links.length > 0) yield* gitOk(dir, who, ["update-index", "--force-remove", "-z", "--stdin"], links.map((p) => `${p}\0`).join(""))
  })

  const stage = Effect.fnUntraced(function* (dir: string, who: Who) {
    yield* dropGitlinks(dir, who)
    const listed = yield* gitOk(dir, who, ["ls-files", "-z", "--others", "--modified", "--deleted", "--exclude-standard"])
    const paths: Array<string> = []
    const left: Array<string> = []
    for (const p of [...new Set(listed.split("\0").filter((x) => x !== "" && !x.endsWith("/")))].toSorted()) {
      if (p === BRIEF_FILE || p === BRIEF_ITEMS_FILE) continue
      if (p.includes("\uFFFD") || (yield* tooBig(dir, p))) left.push(p)
      else paths.push(p)
    }
    if (left.length > 0) yield* Effect.logInfo(`${dir}: not committing files over ${MAX_COMMITTED} bytes, or not named in UTF-8: ${left.join(", ")}`)
    if (paths.length === 0) return
    yield* gitOk(dir, who, ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], paths.map((p) => `${p}\0`).join(""))
    yield* dropGitlinks(dir, who)
  })

  const commitAllLocked = Effect.fnUntraced(function* (dir: string, who: Who, message: string | null) {
    yield* stage(dir, who)
    const changed = (yield* gitOk(dir, who, ["diff", "--cached", "--name-only"])).split("\n").filter((l) => l !== "")
    if (changed.length === 0) return null
    yield* gitOk(dir, who, ["commit", "-q", "--no-verify", "-m", message ?? changedMessage(changed)])
    return (yield* gitOk(dir, who, ["rev-parse", "HEAD"])).trim()
  })

  const inNestedRepo = Effect.fnUntraced(function* (dir: string, rel: string) {
    let p = dir
    for (const c of rel
      .split("/")
      .filter((x) => x !== "" && x !== ".")
      .slice(0, -1)) {
      p = `${p}/${c}`
      if (Option.isSome(yield* lstat(`${p}/.git`))) return true
    }
    return false
  })

  const commitFileLocked = Effect.fnUntraced(function* (dir: string, who: Who, rel: string, message: string) {
    if (!(yield* isRepo(dir)) || (yield* inNestedRepo(dir, rel))) return null
    yield* dropGitlinks(dir, who)
    const tracked = (yield* git(dir, who, ["ls-files", "--error-unmatch", "--", rel])).ok
    if (!tracked) {
      if (yield* tooBig(dir, rel)) return null
      if ((yield* gitOk(dir, who, ["ls-files", "--others", "--ignored", "--exclude-standard", "--", rel])).trim() !== "") return null
    }
    yield* gitOk(dir, who, ["add", "-A", "--", rel])
    if ((yield* git(dir, who, ["diff", "--cached", "--quiet", "--", rel])).ok) return null
    yield* gitOk(dir, who, ["commit", "-q", "--no-verify", "-m", message, "--", rel])
    return (yield* gitOk(dir, who, ["rev-parse", "HEAD"])).trim()
  })

  const inHistory = Effect.fnUntraced(function* (dir: string, rel: string) {
    return (
      (yield* git(dir, "User", ["ls-files", "--error-unmatch", "--", rel])).ok &&
      (yield* git(dir, "User", ["diff", "--quiet", "--no-ext-diff", "--no-textconv", "HEAD", "--", rel])).ok
    )
  })

  const list = Effect.fnUntraced(function* (dir: string, today: string) {
    const told = loaded(today)
    const found: Array<readonly [string, FileSystem.File.Info]> = []
    let walked = 0
    const stack: Array<readonly [string, string, number]> = [[dir, "", 0]]
    while (stack.length > 0) {
      const [d, prefix, depth] = stack.pop() ?? [dir, "", 0]
      for (const name of yield* fs.readDirectory(d).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))) {
        const rel = prefix === "" ? name : `${prefix}/${name}`
        if (++walked > MAX_WALKED && kindOf(rel) !== "user" && kindOf(rel) !== "memory") continue
        if (prefix === "" && (name === BRIEF_FILE || name === BRIEF_ITEMS_FILE)) continue
        const meta = yield* lstat(`${d}/${name}`)
        if (Option.isNone(meta)) continue
        if (meta.value.type === "Directory") {
          if (name !== ".git" && depth < MAX_DEPTH) stack.push([`${d}/${name}`, rel, depth + 1])
        } else if (meta.value.type === "File") found.push([rel, meta.value])
      }
    }
    return yield* Effect.forEach(
      found.toSorted(([a], [b]) => compareFiles(a, b)).slice(0, MAX_LISTED),
      Effect.fnUntraced(function* ([rel, meta]): Effect.fn.Return<MemoryFileInfo> {
        let chars: number | null = null
        if (told.includes(rel) && Number(meta.size) <= MAX_FILE) {
          const bytes = yield* readPlain(`${dir}/${rel}`)
          if (Option.isSome(bytes)) {
            const text = Result.try({ try: () => utf8.decode(bytes.value), catch: () => null })
            if (Result.isSuccess(text)) chars = charCount(text.success)
          }
        }
        return {
          path: rel,
          kind: kindOf(rel),
          size: Number(meta.size),
          chars,
          modified: Option.match(meta.mtime, { onNone: () => null, onSome: (d) => d.toISOString() }),
        }
      }),
      { concurrency: 1 },
    )
  })

  return {
    git,
    gitOk,
    lstat,
    isRealDir,
    realDir,
    seed,
    isRepo,
    readPlain,
    readForPrompt,
    readNotes,
    resolve,
    readText,
    writeFile,
    commitAllLocked,
    commitFileLocked,
    inHistory,
    list,
  }
}

export type Workspace = ReturnType<typeof makeWorkspace>
