import { Effect, Option } from "effect"
import type { FileSystem } from "effect"
import { byteString, fsPath, head, lossy, nulList, splitNul, withScratchIndex } from "./git.ts"
import type { Tools } from "./git.ts"
import { CheckpointFailed } from "./model.ts"

export interface Restored {
  readonly written: number
  readonly removed: number
  readonly skipped: ReadonlyArray<string>
  readonly changed: ReadonlySet<string>
  readonly hidden: ReadonlySet<string>
}

const parts = (rel: string): Array<string> | null => {
  if (rel.startsWith("/")) return null
  const ps = rel.split("/").filter((p, i) => p !== "" && !(p === "." && i > 0))
  return ps.some((p) => p === "." || p === "..") ? null : ps
}

const lstat = (fs: FileSystem.FileSystem, path: string) => Effect.map(Effect.option(fs.lstat(path)), Option.getOrNull)

const safeToWrite = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, top: string, rel: string, inNow: boolean) {
  const ps = parts(rel)
  if (ps === null || ps.length === 0) return false
  let dir = ""
  for (const d of ps.slice(0, -1)) {
    dir = dir === "" ? d : `${dir}/${d}`
    const path = fsPath(top, dir)
    if (path === null) return false
    const m = yield* lstat(fs, path)
    if (m === null) return true
    if (m.type !== "Directory" || (yield* lstat(fs, `${path}/.git`)) !== null) return false
  }
  const path = fsPath(top, rel)
  if (path === null) return false
  const m = yield* lstat(fs, path)
  return m === null ? true : m.type === "Directory" ? false : inNow
})

const removeFile = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, top: string, rel: string) {
  const ps = parts(rel)
  if (ps === null) return yield* new CheckpointFailed({ reason: `${lossy(rel)} is not a path in the worktree` })
  if (ps.length === 0) return "absent" as const
  const dirs: Array<string> = []
  let dir = ""
  for (const d of ps.slice(0, -1)) {
    dir = dir === "" ? d : `${dir}/${d}`
    const path = fsPath(top, dir)
    if (path === null) return "skipped" as const
    const m = yield* lstat(fs, path)
    if (m === null || m.type !== "Directory") return "absent" as const
    dirs.push(path)
  }
  const path = fsPath(top, rel)
  if (path === null) return "skipped" as const
  const m = yield* lstat(fs, path)
  if (m === null || m.type === "Directory") return "absent" as const
  yield* fs.remove(path).pipe(Effect.mapError((e) => new CheckpointFailed({ reason: `removing ${lossy(rel)}: ${e.message}` })))
  for (const d of dirs.toReversed()) {
    const left = yield* Effect.option(fs.readDirectory(d))
    if (Option.isNone(left) || left.value.length > 0) break
    if (Option.isNone(yield* Effect.option(fs.remove(d, { recursive: true })))) break
  }
  return "removed" as const
})

export const restore = Effect.fnUntraced(function* (t: Tools, top: string, now: string, to: string) {
  const raw = yield* t.ok(top, ["diff-tree", "-r", "-z", "--no-renames", now, to])
  const hidden = new Set<string>()
  for (const e of splitNul(yield* t.ok(top, ["ls-files", "-v", "-z"]))) {
    const tag = e[0] ?? ""
    if (e.length > 2 && (tag === "S" || (tag >= "a" && tag <= "z"))) hidden.add(e.slice(2))
  }
  const skipped: Array<string> = []
  const changed = new Set<string>()
  const write: Array<readonly [string, boolean]> = []
  const remove: Array<string> = []
  const fields = byteString(raw).split("\0")
  for (let i = 0; i < fields.length; i++) {
    const meta = fields[i] ?? ""
    if (meta === "") continue
    if (i + 1 >= fields.length) break
    const path = fields[++i] ?? ""
    const m = meta.replace(/^:+/, "").split(" ")
    const [oldMode, newMode] = [m[0] ?? "", m[1] ?? ""]
    if (oldMode === "160000" || newMode === "160000" || hidden.has(path)) skipped.push(lossy(path))
    else if (newMode === "000000") remove.push(path)
    else write.push([path, oldMode !== "000000"])
  }
  let removed = 0
  for (const p of remove) {
    const done = yield* removeFile(t.fs, top, p)
    if (done === "removed") {
      removed += 1
      changed.add(p)
    } else if (done === "skipped") skipped.push(lossy(p))
  }
  const ok: Array<string> = []
  for (const [p, inNow] of write) {
    if (yield* safeToWrite(t.fs, top, p, inNow)) ok.push(p)
    else skipped.push(lossy(p))
  }
  if (ok.length > 0) {
    yield* withScratchIndex(t, top, false, (env) =>
      Effect.andThen(t.ok(top, ["read-tree", to], { env }), t.ok(top, ["checkout-index", "-f", "-z", "--stdin"], { env, stdin: nulList(ok) })),
    )
    for (const p of ok) changed.add(p)
  }
  return { written: ok.length, removed, skipped, changed, hidden } satisfies Restored
})

export const unstaged = Effect.fnUntraced(function* (t: Tools, top: string, paths: ReadonlySet<string>) {
  if (paths.size === 0 || (yield* head(t, top)) === null) return
  yield* t.ok(top, ["--literal-pathspecs", "reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"], { stdin: nulList([...paths].toSorted()) })
})
