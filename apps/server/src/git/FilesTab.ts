import { Context, Effect, FileSystem, Layer } from "effect"
import type { GitFileContent, GitSymbol, GitSymbolHit, GitTree, TaskId } from "@huntaway/contracts"
import { definesName, isName, occurrences } from "@huntaway/shared"
import { badPath, outsideFolder } from "./changes/parse.ts"
import { ChangesInvalid, type ChangesError } from "./ChangesTab.ts"
import { clearLocation, Git } from "./Git.ts"
import { lines } from "./paths.ts"
import { TaskBase } from "./TaskBase.ts"

export const MAX_FILES = 50_000
export const MAX_FILE = 2 * 1024 * 1024
const SNIFF = 8000
export const MAX_HITS = 1000
const MAX_HIT_TEXT = 400
export const MAX_OPEN = 200
export const MAX_IN_FOLDER = 5000
const MAX_GREP = 4 * 1024 * 1024

export interface FilesOptions {
  readonly ignored?: boolean
  readonly open?: ReadonlyArray<string>
}

const invalid = (field: string, reason: string) => new ChangesInvalid({ field, reason })
const lossy = new TextDecoder()
const strict = new TextDecoder("utf-8", { fatal: true })
const decode = (bytes: Uint8Array) => {
  try {
    return { text: strict.decode(bytes), utf8: true }
  } catch {
    return { text: lossy.decode(bytes), utf8: false }
  }
}

const scope = (folder: string | null) => ["--", ...(folder !== null ? [folder] : [])]
const outsideView = (p: string, folder: string | null) =>
  (p.split("/").some((c) => c.toLowerCase() === ".git") ? `not a file of the working tree: ${p}` : null) ?? (folder !== null ? outsideFolder(p, folder) : null)

const entries = (o: { readonly stdout: Uint8Array; readonly truncated: boolean }) => {
  const list = lossy.decode(o.stdout).split("\0")
  if (o.truncated) list.pop()
  return list
}

export function parseGrep(out: string, name: string): Array<GitSymbolHit> {
  const hits: Array<GitSymbolHit> = []
  for (const row of out.split("\n")) {
    const a = row.indexOf("\0")
    const b = a < 0 ? -1 : row.indexOf("\0", a + 1)
    if (b < 0) continue
    const path = row.slice(0, a)
    const line = Number(row.slice(a + 1, b))
    const full = row.slice(b + 1)
    if (!Number.isInteger(line)) continue
    const column = occurrences(full.length > 4 * MAX_HIT_TEXT ? full.slice(0, 4 * MAX_HIT_TEXT) : full, name)[0] ?? -1
    const from = column > MAX_HIT_TEXT / 2 ? column - MAX_HIT_TEXT / 4 : 0
    hits.push({
      path,
      line,
      column: column < 0 ? -1 : column - from,
      text: full.slice(from, from + MAX_HIT_TEXT),
      definition: full.length <= 1000 && definesName(full, name, path),
    })
  }
  return hits
}

export function orderHits(hits: ReadonlyArray<GitSymbolHit>, from: string | undefined): Array<GitSymbolHit> {
  const rank = (h: GitSymbolHit) => (h.definition ? 0 : 2) + (h.path === from ? 0 : 1)
  return hits
    .map((h, i) => ({ h, i }))
    .toSorted((x, y) => rank(x.h) - rank(y.h) || x.i - y.i)
    .map(({ h }) => h)
}

export class FilesTab extends Context.Service<FilesTab>()("huntaway-server/git/FilesTab", {
  make: Effect.gen(function* () {
    const g = yield* Git
    const base = yield* TaskBase
    const fs = yield* FileSystem.FileSystem

    const run = (dir: string, args: ReadonlyArray<string>, max?: number) =>
      g.bytes(dir, ["-c", "core.quotePath=false", ...args], { noLocks: true, env: clearLocation, ...(max !== undefined ? { maxBytes: max } : {}) })

    const repoOf = Effect.fnUntraced(function* (task: TaskId) {
      const { dir } = yield* base.changesDir(task)
      const o = yield* run(dir, ["rev-parse", "--show-toplevel", "--show-prefix"])
      if (!o.ok) return null
      const [top = "", prefix = ""] = lines(lossy.decode(o.stdout))
      return { top, folder: prefix !== "" ? prefix : null }
    })

    const need = Effect.fnUntraced(function* (task: TaskId) {
      const repo = yield* repoOf(task)
      if (repo === null) return yield* invalid("repository", "not a git repository")
      return repo
    })

    const listFolder = Effect.fnUntraced(function* (top: string, folder: string | null, path: string) {
      const none: ReadonlyArray<string> = []
      const realTop = yield* fs.realPath(top).pipe(Effect.orElseSucceed(() => top))
      const real = yield* fs.realPath(`${top}/${path}`).pipe(Effect.orElseSucceed(() => null))
      if (real === null || !real.startsWith(`${realTop}/`) || outsideView(real.slice(realTop.length + 1), folder) !== null) return none
      const names = yield* fs.readDirectory(real).pipe(Effect.orElseSucceed(() => none))
      const listed = yield* Effect.forEach(
        names.filter((n) => n.toLowerCase() !== ".git").slice(0, MAX_IN_FOLDER),
        (name) =>
          fs.stat(`${real}/${name}`).pipe(
            Effect.map((info) => (info.type === "Directory" ? [`${path}/${name}/`] : info.type === "File" ? [`${path}/${name}`] : [])),
            Effect.orElseSucceed(() => [`${path}/${name}`]),
          ),
        { concurrency: 32 },
      )
      return listed.flat()
    })

    const ignoredOf = Effect.fnUntraced(function* (top: string, folder: string | null, open: ReadonlyArray<string>) {
      const o = yield* run(
        top,
        ["--literal-pathspecs", "ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory", ...scope(folder)],
        8 * 1024 * 1024,
      )
      if (!o.ok) return yield* invalid("repository", o.stderr.trim() || "git ls-files failed")
      const listed = entries(o).filter((p) => p !== "")
      const folders = listed.filter((p) => p.endsWith("/"))
      const opened = open.filter((p) => badPath(p) === null && outsideView(p, folder) === null && folders.some((f) => `${p}/`.startsWith(f))).slice(0, MAX_OPEN)
      const more = yield* Effect.forEach(opened, (p) => listFolder(top, folder, p), { concurrency: 4 })
      const all = [...new Set([...listed, ...more.flat()])].toSorted()
      return { ignored: all.slice(0, MAX_FILES), truncated: o.truncated || all.length > MAX_FILES }
    })

    const files = Effect.fn("FilesTab.files")(function* (id: TaskId, options?: FilesOptions): Effect.fn.Return<GitTree, ChangesError> {
      const repo = yield* repoOf(id)
      if (repo === null) return { available: false, reason: "not a git repository", files: [], truncated: false }
      const { top, folder } = repo
      const tracked = yield* run(top, ["--literal-pathspecs", "ls-files", "-z", "--cached", "--stage", ...scope(folder)], 32 * 1024 * 1024)
      if (!tracked.ok) return yield* invalid("repository", tracked.stderr.trim() || "git ls-files failed")
      const others = yield* run(top, ["--literal-pathspecs", "ls-files", "-z", "--others", "--exclude-standard", ...scope(folder)], 32 * 1024 * 1024)
      if (!others.ok) return yield* invalid("repository", others.stderr.trim() || "git ls-files failed")
      const deleted = yield* run(top, ["--literal-pathspecs", "ls-files", "-z", "--deleted", ...scope(folder)])
      const gone = new Set(lossy.decode(deleted.stdout).split("\0"))
      const cached = entries(tracked).flatMap((e) => {
        const tab = e.indexOf("\t")
        return tab < 0 || e.startsWith("160000 ") ? [] : [e.slice(tab + 1)]
      })
      const all = [...new Set([...cached, ...entries(others)])].filter((p) => p !== "" && !p.endsWith("/") && !gone.has(p)).toSorted()
      const truncated = tracked.truncated || others.truncated || all.length > MAX_FILES
      const result: GitTree = { available: true, folder, files: all.slice(0, MAX_FILES), truncated }
      if (options?.ignored !== true) return result
      const ignored = yield* ignoredOf(top, folder, options.open ?? [])
      return { available: true, folder, files: result.files, truncated: truncated || ignored.truncated, ignored: ignored.ignored }
    })

    const read = Effect.fn("FilesTab.read")(function* (id: TaskId, path: string): Effect.fn.Return<GitFileContent, ChangesError> {
      const { top, folder } = yield* need(id)
      const outside = (p: string) => outsideView(p, folder)
      const bad = badPath(path) ?? outside(path)
      if (bad !== null) return yield* invalid("path", bad)
      const missing = () => invalid("path", `no such file: ${path}`)
      const realTop = yield* fs.realPath(top).pipe(Effect.mapError(missing))
      const real = yield* fs.realPath(`${top}/${path}`).pipe(Effect.mapError(missing))
      if (!real.startsWith(`${realTop}/`)) return yield* invalid("path", `${path} is a link out of the repository`)
      if (outside(real.slice(realTop.length + 1)) !== null) return yield* invalid("path", `${path} is a link out of the project's files`)
      const info = yield* fs.stat(real).pipe(Effect.mapError(missing))
      if (info.type !== "File") return yield* invalid("path", `${path} isn't a file`)
      const size = Number(info.size)
      if (size > MAX_FILE) return { path, size, too_large: true }
      const bytes = yield* fs.readFile(real).pipe(Effect.mapError(missing))
      if (bytes.subarray(0, SNIFF).includes(0)) return { path, size, binary: true }
      const { text, utf8 } = decode(bytes)
      return { path, size, text, ...(utf8 ? {} : { not_utf8: true }) }
    })

    const symbol = Effect.fn("FilesTab.symbol")(function* (id: TaskId, name: string, from: string | undefined): Effect.fn.Return<GitSymbol, ChangesError> {
      if (!isName(name)) return yield* invalid("name", `not a symbol's name: ${name.slice(0, 100)}`)
      const { top, folder } = yield* need(id)
      const o = yield* run(
        top,
        [
          "--literal-pathspecs",
          "grep",
          "-n",
          "-z",
          "-I",
          "-w",
          "-F",
          "--untracked",
          "--no-color",
          "--no-recurse-submodules",
          "--no-column",
          "-e",
          name,
          ...scope(folder),
        ],
        MAX_GREP,
      )
      if (!o.ok && o.code !== 1) return yield* invalid("repository", o.stderr.trim() || "git grep failed")
      const hits = parseGrep(lossy.decode(o.stdout), name)
      if (o.truncated) hits.pop()
      return { name, hits: orderHits(hits, from).slice(0, MAX_HITS), truncated: o.truncated || hits.length > MAX_HITS }
    })

    return { files, read, symbol }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
