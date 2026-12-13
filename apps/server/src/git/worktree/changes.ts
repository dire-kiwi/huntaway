import { Effect } from "effect"
import type { DiffResult, Project, Task } from "@huntaway/contracts"
import type { GitShape } from "../Git.ts"
import { truncate } from "../paths.ts"
import { taskBase } from "./stacks.ts"
import type { Lookup } from "./stacks.ts"
import { compareRef } from "./upstream.ts"

export const startRef = (task: string): string => `refs/huntaway/start/${task}`
export const forgetStart = (g: GitShape, repo: string, task: string) => g.run(repo, ["update-ref", "-d", startRef(task)]).pipe(Effect.ignore)

const mergeBase = (g: GitShape, dir: string, a: string, b: string) =>
  g.run(dir, ["merge-base", a, b]).pipe(
    Effect.map((o) => (o.ok ? o.stdout.trim() : null)),
    Effect.orElseSucceed(() => null),
  )

export const keepStart = Effect.fnUntraced(function* (g: GitShape, dir: string, task: Task, head: string) {
  const kept = startRef(task.id)
  const at = yield* g.commit(dir, kept)
  if (at === null || task.base_branch === null) return
  const taken = yield* mergeBase(g, dir, yield* compareRef(g, dir, task.base_branch), head)
  if (taken !== null && taken !== at && (yield* g.isAncestor(dir, at, taken))) yield* g.run(dir, ["update-ref", kept, taken, at]).pipe(Effect.ignore)
})

export interface ChangesBase {
  readonly base: string | null
  readonly start: string | null
}

export const changesBaseAt = Effect.fnUntraced(function* (g: GitShape, get: Lookup, dir: string, task: Task, project: Project | null, head: string) {
  const base = yield* taskBase(get, task, project)
  const from: Array<string> = []
  if (base !== null) from.push(yield* compareRef(g, dir, base))
  const sf = task.start_from
  if (sf?.type === "task") {
    if (task.base_branch !== null && task.base_branch !== base) from.push(yield* compareRef(g, dir, task.base_branch))
  } else if (sf?.type === "commit") from.push(sf.commit)
  if (sf !== null) {
    const kept = startRef(task.id)
    yield* keepStart(g, dir, task, head)
    if ((yield* g.commit(dir, kept)) !== null) from.push(kept)
  }
  let start: string | null = null
  for (const rev of from) {
    const mb = yield* mergeBase(g, dir, rev, head)
    if (mb !== null && (start === null || (yield* g.isAncestor(dir, start, mb)))) start = mb
  }
  return { base, start } satisfies ChangesBase
})

export const changesBase = Effect.fnUntraced(function* (g: GitShape, get: Lookup, dir: string, task: Task, project: Project | null) {
  if (task.worktree_state !== "ready") return { base: yield* taskBase(get, task, project), start: null } satisfies ChangesBase
  return yield* changesBaseAt(g, get, dir, task, project, "HEAD")
})

export interface WorkScope {
  readonly ref: string | null
  readonly ownStart: boolean
}

export const workScope = Effect.fnUntraced(function* (g: GitShape, get: Lookup, dir: string, task: Task, project: Project | null) {
  const b = yield* taskBase(get, task, project)
  const base = b !== null ? yield* compareRef(g, dir, b) : null
  const plain: WorkScope = { ref: base, ownStart: false }
  if (task.start_from === null) return plain
  const { start } = yield* changesBase(g, get, dir, task, project)
  if (start === null) return plain
  const left = base !== null ? yield* mergeBase(g, dir, base, "HEAD") : null
  return { ref: start, ownStart: left !== start } satisfies WorkScope
})

const PATCH_LIMIT = 2_000_000
const DIFF = ["diff", "--no-color", "--no-ext-diff"]
const PATCH = [...DIFF, "--src-prefix=a/", "--dst-prefix=b/"]
const UNTRACKED_DIFFS = 50

const placeOf = Effect.fnUntraced(function* (g: GitShape, dir: string) {
  const o = yield* g.run(dir, ["rev-parse", "--show-toplevel", "--show-prefix"])
  const [top = dir, prefix = ""] = o.ok ? o.stdout.split("\n") : []
  return { top, prefix, scope: prefix !== "" ? ["--", "."] : [] }
})

export const dirDiff = Effect.fnUntraced(function* (g: GitShape, get: Lookup, dir: string, task: Task, project: Project | null) {
  const { base, start } = yield* changesBase(g, get, dir, task, project)
  const from = start ?? "HEAD"
  const { top, scope } = yield* placeOf(g, dir)
  const stat = (yield* g.run(dir, [...DIFF, "--stat=200", from, ...scope])).stdout
  const patch = (yield* g.run(dir, [...PATCH, from, ...scope])).stdout
  const untracked = (yield* g.ok(dir, ["ls-files", "-z", "--others", "--exclude-standard", "--full-name"])).split("\0").filter((f) => f !== "")
  let untrackedPatch = ""
  for (const f of untracked.slice(0, UNTRACKED_DIFFS)) untrackedPatch += (yield* g.run(top, [...PATCH, "--no-index", "--", "/dev/null", f])).stdout
  const commits = start !== null ? (yield* g.run(dir, ["log", "--oneline", `${start}..HEAD`])).stdout : ""
  return { available: true, dir, base, merge_base: start, commits, stat, patch: truncate(patch + untrackedPatch, PATCH_LIMIT), untracked } satisfies DiffResult
})

export const branchDiff = Effect.fnUntraced(function* (g: GitShape, get: Lookup, repo: string, task: Task, project: Project | null) {
  const branch = task.branch
  if (branch === null || branch === "") return { available: false, reason: "the task has no worktree or branch" } satisfies DiffResult
  const head = `refs/heads/${branch}`
  if (!(yield* g.run(repo, ["rev-parse", "--verify", "--quiet", head])).ok) {
    return { available: false, reason: `the task has no worktree, and its branch ${branch} is gone` } satisfies DiffResult
  }
  const { base, start } = yield* changesBaseAt(g, get, repo, task, project, head)
  const from = start ?? head
  const stat = (yield* g.run(repo, [...DIFF, "--stat=200", from, head])).stdout
  const patch = (yield* g.run(repo, [...PATCH, from, head])).stdout
  const commits = start !== null ? (yield* g.run(repo, ["log", "--oneline", `${start}..${head}`])).stdout : ""
  return { available: true, dir: repo, base, merge_base: start, commits, stat, patch: truncate(patch, PATCH_LIMIT), untracked: [], branch } satisfies DiffResult
})
