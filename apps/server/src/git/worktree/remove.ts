import { Effect } from "effect"
import type { FileSystem } from "effect"
import type { Project } from "@huntaway/contracts"
import type { GitShape } from "../Git.ts"
import { pathStartsWith, samePath } from "../paths.ts"
import { fail, fromGit, WorktreeFailed } from "./failed.ts"

export const removableByHand = Effect.fnUntraced(function* (g: GitShape, project: Pick<Project, "worktrees_root">, repo: string, wt: string) {
  const canon = (p: string) => Effect.map(g.canonicalize(p), (c) => c ?? p)
  const root = yield* canon(project.worktrees_root)
  const wtC = yield* canon(wt)
  const repoC = yield* canon(repo)
  if (!pathStartsWith(wtC, root) || samePath(wtC, root) || samePath(wtC, repoC)) return false
  const o = yield* g.run(wtC, ["rev-parse", "--absolute-git-dir"]).pipe(Effect.orElseSucceed(() => null))
  return o !== null && o.ok ? !o.stdout.trim().endsWith("/.git") : true
})

const splitNul = (s: string) => {
  const parts = s.split("\0")
  if (parts.length > 0 && parts[parts.length - 1] === "") parts.pop()
  return parts
}

const hashObject = Effect.fnUntraced(function* (g: GitShape, wt: string, path: string, noLocks: boolean) {
  const out = yield* g.run(wt, ["hash-object", "--stdin-paths"], { stdin: `${path}\n`, noLocks }).pipe(Effect.mapError(fromGit))
  if (!out.ok) return yield* fail(`git hash-object -- ${path} failed: ${out.stderr.trim()}`)
  return out.stdout.trim()
})

export const uncommitted = Effect.fnUntraced(function* (g: GitShape, fs: FileSystem.FileSystem, wt: string, options: { readonly noLocks?: boolean } = {}) {
  const noLocks = options.noLocks ?? false
  const status = yield* g.ok(wt, ["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"], { noLocks }).pipe(Effect.mapError(fromGit))
  const out = status
    .split("\n")
    .filter((l) => l.trim() !== "")
    .map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  const index = yield* g.ok(wt, ["ls-files", "-v", "-s", "-z"], { noLocks }).pipe(Effect.mapError(fromGit))
  const fileMode = yield* g.run(wt, ["config", "--type=bool", "core.fileMode"], { noLocks }).pipe(
    Effect.map((o) => o.stdout.trim() !== "false"),
    Effect.orElseSucceed(() => true),
  )
  for (const entry of splitNul(index)) {
    const tab = entry.indexOf("\t")
    if (tab < 0) continue
    const [tag, mode, object] = entry.slice(0, tab).split(" ")
    const path = entry.slice(tab + 1)
    if (tag === undefined || mode === undefined || object === undefined) continue
    const assumed = /^[a-z]+$/.test(tag)
    if (!(assumed || tag === "S")) continue
    const file = yield* fs.lstat(`${wt}/${path}`).pipe(
      Effect.map((info): FileSystem.File.Info | null => info),
      Effect.catch((e) => (e.reason._tag === "NotFound" ? Effect.succeed(null) : fail(`checking ${path}: ${e.message}`))),
    )
    if (file === null) continue
    const same =
      file.type === "File" &&
      ["100644", "100755"].includes(mode) &&
      (!fileMode || ((file.mode & 0o100) !== 0) === (mode === "100755")) &&
      (yield* hashObject(g, wt, path, noLocks)) === object
    if (!same) out.push(` M ${path} (marked ${assumed ? "assume-unchanged" : "skip-worktree"})`)
  }
  return out.join("\n")
})

export const stray = Effect.fnUntraced(function* (g: GitShape, wt: string) {
  const o = yield* g.run(wt, ["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"]).pipe(Effect.mapError(fromGit))
  if (!o.ok) return yield* fail(`git rev-list failed: ${o.stderr.trim()}`)
  const t = o.stdout.trim()
  if (!/^\d+$/.test(t)) return yield* fail("invalid digit found in string")
  return Number(t)
})

export const noStrays = Effect.fnUntraced(function* (g: GitShape, wt: string) {
  const n = yield* stray(g, wt).pipe(Effect.mapError((e) => new WorktreeFailed({ reason: `checking the worktree for commits on no branch: ${e.reason}` })))
  return n > 0 ? yield* fail(`worktree has ${n} commit${n === 1 ? "" : "s"} on no branch (a detached HEAD), which would be lost`) : undefined
})
