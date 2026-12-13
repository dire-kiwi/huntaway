import { Context, Effect, FileSystem, Layer, Schema } from "effect"
import type { GitFileDiff, GitResetMode, Project, Task, GitShown, GitStashAction, GitStashMode, GitStatus, TaskId } from "@huntaway/contracts"
import type { TaskNotFound } from "../tasks/Tasks.ts"
import {
  badPath,
  badRev,
  BASE_COMMITS,
  listed,
  LOG_FORMAT,
  MAX_COMMITS,
  MAX_DIFF,
  numstatPaths,
  outsideFolder,
  parseLog,
  parseShown,
  parseStashes,
  parseStatus,
  REPO_STATES,
  SHOW_FORMAT,
  STASH_FORMAT,
  withPaths,
} from "./changes/parse.ts"
import { clearLocation, Git } from "./Git.ts"
import type { GitFailed } from "./Git.ts"
import { lines, truncate } from "./paths.ts"
import { TaskBase } from "./TaskBase.ts"

export class ChangesRefused extends Schema.TaggedError<ChangesRefused, { readonly brand: unique symbol }>()("ChangesRefused", {
  reason: Schema.Literals(["git_refused", "whole_repository", "changed_meanwhile"]),
  detail: Schema.String,
}) {}

export class ChangesInvalid extends Schema.TaggedError<ChangesInvalid, { readonly brand: unique symbol }>()("ChangesInvalid", {
  field: Schema.String,
  reason: Schema.String,
}) {}

export type ChangesError = TaskNotFound | ChangesRefused | ChangesInvalid | GitFailed

export interface StashRequest {
  readonly action: GitStashAction
  readonly mode?: GitStashMode | undefined
  readonly message?: string | undefined
  readonly index?: number | undefined
  readonly sha?: string | undefined
}

interface Repo {
  readonly top: string
  readonly dir: string
  readonly folder: string | null
  readonly task: Task
  readonly project: Project
}

interface Out {
  readonly ok: boolean
  readonly stdout: string
  readonly stderr: string
  readonly utf8: boolean
  readonly truncated: boolean
}

const DIFF_ARGS = ["--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/"]
const lossy = new TextDecoder()
const strict = new TextDecoder("utf-8", { fatal: true })
const isUtf8 = (bytes: Uint8Array) => {
  try {
    strict.decode(bytes)
    return true
  } catch {
    return false
  }
}

const invalid = (field: string, reason: string) => new ChangesInvalid({ field, reason })
const failed = (o: Out) => new ChangesRefused({ reason: "git_refused", detail: [o.stderr.trim(), o.stdout.trim()].find((m) => m !== "") ?? "git failed" })

const wholeRepo = (repo: Repo, what: string) =>
  repo.folder === null
    ? Effect.void
    : Effect.fail(
        new ChangesRefused({
          reason: "whole_repository",
          detail: `${what} would act on the whole repository at ${repo.top}, and the project's folder is only its ${repo.folder} folder: do it in a terminal there`,
        }),
      )

const checkPaths = (repo: Repo, paths: ReadonlyArray<string>) => {
  for (const p of paths) {
    const bad = badPath(p) ?? (repo.folder !== null ? outsideFolder(p, repo.folder) : null)
    if (bad !== null) return Effect.fail(invalid("paths", bad))
  }
  return Effect.void
}

const orAll = (repo: Repo, paths: ReadonlyArray<string>): ReadonlyArray<string> => (repo.folder !== null && paths.length === 0 ? [repo.folder] : paths)

export class ChangesTab extends Context.Service<ChangesTab>()("huntaway-server/git/ChangesTab", {
  make: Effect.gen(function* () {
    const g = yield* Git
    const base = yield* TaskBase
    const fs = yield* FileSystem.FileSystem

    const run = Effect.fnUntraced(function* (dir: string, args: ReadonlyArray<string>, stdin?: string, max?: number) {
      const o = yield* g.bytes(dir, ["-c", "core.quotePath=false", ...args], {
        noLocks: true,
        env: { ...clearLocation, GIT_EDITOR: "true" },
        ...(stdin !== undefined ? { stdin } : {}),
        ...(max !== undefined ? { maxBytes: max } : {}),
      })
      return { ok: o.ok, stdout: lossy.decode(o.stdout), stderr: o.stderr, utf8: isUtf8(o.stdout), truncated: o.truncated } satisfies Out
    })

    const runOk = Effect.fnUntraced(function* (dir: string, args: ReadonlyArray<string>, stdin?: string) {
      const o = yield* run(dir, args, stdin)
      if (!o.ok) return yield* failed(o)
      return o.stdout
    })

    const repoOf = Effect.fnUntraced(function* (task: TaskId) {
      const { dir, task: t, project } = yield* base.changesDir(task)
      const o = yield* run(dir, ["rev-parse", "--show-toplevel", "--show-prefix"])
      if (!o.ok) return null
      const ls = lines(o.stdout)
      return { top: ls[0] ?? "", dir, folder: ls[1] !== undefined && ls[1] !== "" ? ls[1] : null, task: t, project } satisfies Repo
    })

    const need = Effect.fnUntraced(function* (task: TaskId) {
      const repo = yield* repoOf(task)
      if (repo === null) return yield* invalid("repository", "not a git repository")
      return repo
    })

    const hasHead = (dir: string) => Effect.map(run(dir, ["rev-parse", "-q", "--verify", "HEAD^{commit}"]), (o) => o.ok)

    const commits = Effect.fnUntraced(function* (dir: string, mergeBase: string | null, upstream: boolean, folder: string | null) {
      const unpushedOut = upstream ? (yield* run(dir, ["rev-list", "-n", String(MAX_COMMITS), "@{upstream}..HEAD"])).stdout : ""
      const unpushed = new Set(lines(unpushedOut))
      const log = (range: string, n: number) =>
        Effect.map(
          run(dir, ["--literal-pathspecs", "log", "--no-show-signature", LOG_FORMAT, "-n", String(n), range, "--", ...(folder !== null ? [folder] : [])]),
          (o) => (o.ok ? o.stdout : ""),
        )
      if (mergeBase !== null) {
        return [...parseLog(yield* log(`${mergeBase}..HEAD`, MAX_COMMITS), true, unpushed), ...parseLog(yield* log(mergeBase, BASE_COMMITS), false, unpushed)]
      }
      return parseLog(yield* log("HEAD", MAX_COMMITS), false, unpushed)
    })

    const stashes = (dir: string) => Effect.map(run(dir, ["stash", "list", "--no-show-signature", STASH_FORMAT]), (o) => parseStashes(o.stdout))

    const repoState = Effect.fnUntraced(function* (dir: string) {
      const o = yield* run(dir, ["rev-parse", "--absolute-git-dir"]).pipe(Effect.orElseSucceed(() => null))
      if (o === null || !o.ok) return null
      const gitDir = o.stdout.trim()
      for (const [file, state] of REPO_STATES) {
        if (yield* fs.exists(`${gitDir}/${file}`).pipe(Effect.orElseSucceed(() => false))) return state
      }
      return null
    })

    const status = Effect.fn("ChangesTab.status")(function* (id: TaskId): Effect.fn.Return<GitStatus, ChangesError> {
      const repo = yield* repoOf(id)
      if (repo === null) return { available: false, reason: "not a git repository" }
      const { top, folder } = repo
      const out = yield* runOk(top, [
        "--literal-pathspecs",
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=all",
        "--",
        ...(folder !== null ? [folder] : []),
      ])
      const st = parseStatus(out)
      const { base: baseBranch, start } = yield* base.changesBase(repo.dir, repo.task, repo.project)
      const list = st.head !== null ? yield* commits(top, start, st.upstream !== null, folder) : []
      return {
        available: true,
        dir: top,
        folder,
        head: st.head,
        branch: st.branch,
        upstream: st.upstream,
        ahead: st.ahead,
        behind: st.behind,
        base: baseBranch,
        merge_base: start,
        state: yield* repoState(top),
        files: st.files,
        truncated: st.truncated,
        commits: list,
        stashes: folder !== null ? [] : yield* stashes(top),
      }
    })

    const diff = Effect.fn("ChangesTab.diff")(function* (
      id: TaskId,
      path: string,
      options: { readonly staged: boolean; readonly untracked: boolean },
    ): Effect.fn.Return<GitFileDiff, ChangesError> {
      const repo = yield* need(id)
      yield* checkPaths(repo, [path])
      const args = ["--literal-pathspecs", "diff", ...DIFF_ARGS]
      if (options.untracked) args.push("--no-index", "--", "/dev/null", path)
      else args.push("--no-renames", ...(options.staged ? ["--cached"] : []), "--", path)
      const o = yield* run(repo.top, args, undefined, MAX_DIFF + 1)
      if (!o.ok && !(options.untracked && o.stdout !== "")) return yield* failed(o)
      if (o.truncated) return { patch: "", too_large: true }
      if (!o.utf8) return { patch: "", not_utf8: true, preview: o.stdout }
      return { patch: o.stdout }
    })

    const show = Effect.fn("ChangesTab.show")(function* (id: TaskId, rev: string, stash: boolean): Effect.fn.Return<GitShown, ChangesError> {
      const bad = badRev(rev)
      if (bad !== null) return yield* invalid("rev", bad)
      const t = (yield* need(id)).top
      if (stash) {
        const args = ["stash", "show", "-p", "--include-untracked", ...DIFF_ARGS, rev]
        let o = yield* run(t, args)
        if (!o.ok)
          o = yield* run(
            t,
            args.filter((a) => a !== "--include-untracked"),
          )
        if (!o.ok) return yield* new ChangesRefused({ reason: "git_refused", detail: o.stderr.trim() })
        return { patch: truncate(o.stdout, MAX_DIFF) }
      }
      const meta = parseShown(yield* runOk(t, ["show", "-s", "--no-show-signature", SHOW_FORMAT, rev, "--"]))
      if (meta === null) return yield* new ChangesRefused({ reason: "git_refused", detail: `can't read commit ${rev}` })
      const patch = yield* runOk(t, ["show", "--format=", "--no-show-signature", "-M", "-m", "--first-parent", ...DIFF_ARGS, rev, "--"])
      return { ...meta, patch: truncate(patch, MAX_DIFF) }
    })

    const stage = Effect.fn("ChangesTab.stage")(function* (id: TaskId, paths: ReadonlyArray<string>): Effect.fn.Return<void, ChangesError> {
      const repo = yield* need(id)
      yield* checkPaths(repo, paths)
      yield* runOk(repo.top, withPaths(["add", "-A"], orAll(repo, paths)))
    })

    const unstage = Effect.fn("ChangesTab.unstage")(function* (id: TaskId, given: ReadonlyArray<string>): Effect.fn.Return<void, ChangesError> {
      const repo = yield* need(id)
      yield* checkPaths(repo, given)
      const paths = orAll(repo, given)
      if (yield* hasHead(repo.top)) yield* runOk(repo.top, withPaths(["reset", "-q", "HEAD"], paths))
      else yield* runOk(repo.top, withPaths(["rm", "-r", "-q", "--cached", "--ignore-unmatch"], paths.length === 0 ? ["."] : paths))
    })

    const discard = Effect.fn("ChangesTab.discard")(function* (
      id: TaskId,
      paths: ReadonlyArray<string>,
      staged: boolean,
    ): Effect.fn.Return<void, ChangesError> {
      if (paths.length === 0) return yield* invalid("paths", "no files to discard")
      const repo = yield* need(id)
      yield* checkPaths(repo, paths)
      const t = repo.top
      for (const p of paths) {
        const info = yield* fs.stat(`${t}/${p}`).pipe(Effect.orElseSucceed(() => null))
        if (info?.type === "Directory") return yield* invalid("paths", `${p} is a folder: discard its files`)
      }
      const inIndex = listed(yield* runOk(t, withPaths(["ls-files", "-z"], paths)), paths)
      const inHead = staged && (yield* hasHead(t)) ? listed(yield* runOk(t, withPaths(["ls-tree", "-r", "-z", "--name-only", "HEAD"], paths)), paths) : []
      const untracked = paths.filter((p) => !inIndex.includes(p) && !inHead.includes(p))
      if (staged) {
        const added = inIndex.filter((p) => !inHead.includes(p))
        if (inHead.length > 0) yield* runOk(t, withPaths(["restore", "--source=HEAD", "--staged", "--worktree"], inHead))
        if (added.length > 0) yield* runOk(t, withPaths(["rm", "-q", "-f"], added))
      } else if (inIndex.length > 0) yield* runOk(t, withPaths(["restore", "--worktree"], inIndex))
      if (untracked.length > 0) yield* runOk(t, withPaths(["clean", "-f", "-q"], untracked))
      return yield* Effect.void
    })

    const apply = Effect.fn("ChangesTab.apply")(function* (
      id: TaskId,
      patch: string,
      options: { readonly cached: boolean; readonly reverse: boolean },
    ): Effect.fn.Return<void, ChangesError> {
      const repo = yield* need(id)
      if (repo.folder !== null) yield* checkPaths(repo, numstatPaths(yield* runOk(repo.top, ["apply", "--numstat", "-z", "-"], patch)))
      yield* runOk(repo.top, ["apply", "--whitespace=nowarn", ...(options.cached ? ["--cached"] : []), ...(options.reverse ? ["-R"] : []), "-"], patch)
    })

    const commit = Effect.fn("ChangesTab.commit")(function* (
      id: TaskId,
      given: string,
      options: { readonly amend: boolean; readonly reword: boolean },
    ): Effect.fn.Return<string, ChangesError> {
      const repo = yield* need(id)
      const t = repo.top
      if (options.amend || options.reword) yield* wholeRepo(repo, "Changing the last commit")
      if (repo.folder !== null) {
        const outside = yield* runOk(t, ["diff", "--cached", "--name-only", "-z", "--", ":(top)", `:(exclude,top,literal)${repo.folder}`])
        const file = outside.split("\0").find((p) => p !== "")
        if (file !== undefined) {
          return yield* new ChangesRefused({
            reason: "git_refused",
            detail: `${file} is staged too, and isn't in the project's folder (${repo.folder}): unstage what's outside it in a terminal at ${t}, or commit it there`,
          })
        }
      }
      const message = given.trim()
      if (message === "" && !(options.amend && !options.reword)) return yield* invalid("message", "the commit needs a message")
      const args = ["commit", "-q"]
      if (options.reword) args.push("--amend", "--only", "--allow-empty")
      else if (options.amend) args.push("--amend")
      args.push(...(message === "" ? ["--no-edit"] : ["-F", "-"]))
      yield* runOk(t, args, message !== "" ? message : undefined)
      return (yield* runOk(t, ["rev-parse", "HEAD"])).trim()
    })

    const stash = Effect.fn("ChangesTab.stash")(function* (id: TaskId, request: StashRequest): Effect.fn.Return<string, ChangesError> {
      const repo = yield* need(id)
      yield* wholeRepo(repo, "Stashing")
      const t = repo.top
      const message = (request.message ?? "").trim()
      if (request.action === "push") {
        const mode = request.mode ?? "all"
        const args = [
          "stash",
          "push",
          ...(mode === "all" ? ["--include-untracked"] : mode === "staged" ? ["--staged"] : ["--keep-index", "--include-untracked"]),
          ...(message !== "" ? ["-m", message] : []),
        ]
        return (yield* runOk(t, args)).trim()
      }
      const { index, sha } = request
      if (index === undefined || sha === undefined) return yield* invalid("index", "which stash?")
      if (index < 0) return yield* invalid("index", `not a stash: ${index}`)
      const name = `stash@{${index}}`
      if ((yield* run(t, ["rev-parse", "-q", "--verify", name])).stdout.trim() !== sha) {
        return yield* new ChangesRefused({ reason: "changed_meanwhile", detail: "the stashes have changed: refresh and try again" })
      }
      return (yield* runOk(t, ["stash", request.action, "-q", name])).trim()
    })

    const reset = Effect.fn("ChangesTab.reset")(function* (id: TaskId, rev: string, mode: GitResetMode): Effect.fn.Return<void, ChangesError> {
      const bad = badRev(rev)
      if (bad !== null) return yield* invalid("rev", bad)
      const repo = yield* need(id)
      yield* wholeRepo(repo, "Resetting")
      return yield* Effect.asVoid(runOk(repo.top, ["reset", "-q", `--${mode}`, `${rev}^{commit}`]))
    })

    return { status, diff, show, stage, unstage, discard, apply, commit, stash, reset }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
