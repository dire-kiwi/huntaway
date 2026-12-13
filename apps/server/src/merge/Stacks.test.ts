import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { git, tempDir } from "@huntaway/testing"
import { Prompts } from "../agents/Prompts.ts"
import { Restack } from "../git/Restack.ts"
import { startRef } from "../git/TaskBase.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { Actor } from "../platform/Changes.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { activeMerge, mergeHeld, stackState, stackWaits } from "../tasks/lanes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { MergeTargets } from "./MergeTargets.ts"
import * as M from "./tests/rows.ts"

Object.assign(process.env, { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" })
const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const test = <A, E>(name: string, body: Effect.Effect<A, E, M.BoardR>, timeout?: number) => it.effect(name, () => M.board(body), timeout)

const write = (dir: string, file: string, text: string) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) => fs.writeFileString(`${dir}/${file}`, text)).pipe(Effect.orDie)
const commitFile = (dir: string, file: string, text: string, msg: string, pushArgs?: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    yield* write(dir, file, text)
    yield* git(dir, ["add", "."])
    yield* git(dir, ["commit", "-q", "-m", msg])
    if (pushArgs) yield* git(dir, ["push", "-q", ...pushArgs])
  })

const level = (p: Project, title: string, file: string, on: Task | null, push = true) =>
  Effect.gen(function* () {
    const made = yield* (yield* Tasks).create({ project_id: p.id, title, ...(on === null ? {} : { start_from: on.key }) }, Actor.user).pipe(Effect.orDie)
    const t = yield* (yield* Worktrees).setup(made.id).pipe(Effect.orDie)
    yield* commitFile(t.worktree_path ?? "", file, `${title}\n`, title, push ? ["-u", "origin", t.branch ?? ""] : undefined)
    return yield* reload(t.id)
  })

const twoLevels = (withRemote = true, upFile = "up.txt", pushUp = withRemote) =>
  Effect.gen(function* () {
    const { project: p, repo, remote } = yield* M.initProject({ key: "X", withRemote })
    const low = yield* level(p, "Low", "low.txt", null, withRemote)
    const up = yield* level(p, "Up", upFile, low, pushUp)
    return { p, repo, remote, low, up }
  })

const squashMerge = (repo: string, t: Task) =>
  Effect.gen(function* () {
    yield* git(repo, ["fetch", "-q", "origin"])
    const tree = yield* git(repo, ["rev-parse", `origin/${t.branch}^{tree}`])
    const sha = yield* git(repo, ["commit-tree", tree, "-p", "origin/master", "-m", `${t.title} (#1)`])
    yield* git(repo, ["push", "-q", "origin", `${sha}:refs/heads/master`])
    return sha
  })

const own = (repo: string, base: string, r: string) =>
  Effect.map(git(repo, ["log", "--reverse", "--format=%s", `${base}..${r}`]), (out) => out.split("\n").filter((l) => l !== ""))
const rev = (repo: string, r: string) => git(repo, ["rev-parse", r])
const restacked = (...ids: ReadonlyArray<TaskId>) => M.settle(ids, 6)
const update = (id: TaskId, patch: Parameters<Tasks["Service"]["update"]>[1]) => M.updateTask(id, patch).pipe(Effect.orDie)
const projectRows = (p: Project) => Effect.flatMap(TaskRepo, (r) => r.projectTasks(p.id))
const squashDone = (repo: string, low: Task, ...ids: ReadonlyArray<TaskId>) =>
  Effect.gen(function* () {
    const sha = yield* squashMerge(repo, low)
    yield* update(low.id, { status: "done" })
    yield* (yield* Reactor).idle
    yield* restacked(...ids)
    return sha
  })

describe("restacking", () => {
  test(
    "a squash-merged level below restacks the level above onto where it went",
    Effect.gen(function* () {
      const { p, repo, remote, low, up } = yield* twoLevels()
      assert.strictEqual(yield* rev(repo, startRef(up.id)), yield* rev(repo, low.branch ?? ""))
      const squash = yield* squashDone(repo, low, up.id)
      const t = yield* reload(up.id)
      const b = t.branch ?? ""
      const bRev = yield* rev(repo, b)
      eq([t.restack, t.base_branch, stackState(yield* projectRows(p), t), yield* own(repo, "origin/master", b)], [null, "master", "merged", ["Up"]])
      eq(
        [yield* rev(repo, `${b}^`), yield* rev(remote, b), yield* rev(t.worktree_path ?? "", "HEAD"), yield* rev(repo, startRef(up.id))],
        [squash, bRev, bRev, squash],
      )
      eq([yield* git(t.worktree_path ?? "", ["status", "--porcelain"]), yield* git(repo, ["config", "--default", "", `branch.${b}.gh-merge-base`])], ["", ""])
      assert.isTrue((yield* M.notices(up.id)).some((n) => n.startsWith("Restacked onto master: 1 commit of its own rebased and pushed to origin")))
    }),
  )

  test(
    "a restack doesn't push to another branch its branch tracks",
    Effect.gen(function* () {
      const { repo, remote, low, up } = yield* twoLevels(true, "up.txt", false)
      yield* git(up.worktree_path ?? "", ["push", "-q", "-u", "origin", "HEAD:refs/heads/shared"])
      const shared = yield* rev(remote, "shared")
      yield* squashDone(repo, low, up.id)
      eq([yield* own(repo, "origin/master", (yield* reload(up.id)).branch ?? ""), yield* rev(remote, "shared")], [["Up"], shared])
    }),
  )

  test(
    "a three-level stack restacks each level on the one below it",
    Effect.gen(function* () {
      const { project: p, repo, remote } = yield* M.initProject({ key: "X", withRemote: true })
      const one = yield* level(p, "One", "one.txt", null)
      const two = yield* level(p, "Two", "two.txt", one)
      const three = yield* level(p, "Three", "three.txt", two)
      yield* squashDone(repo, one, two.id, three.id)
      const [t2, t3a] = [yield* reload(two.id), yield* reload(three.id)]
      const [b2, b3] = [two.branch ?? "", t3a.branch ?? ""]
      eq([t2.restack, t2.base_branch, t3a.restack, t3a.base_branch, stackState(yield* projectRows(p), t3a)], [null, "master", null, b2, "open"])
      eq(
        [yield* own(repo, "origin/master", b3), yield* rev(repo, `${b3}^`), yield* rev(remote, b3), yield* rev(repo, startRef(three.id))],
        [["Two", "Three"], yield* rev(repo, b2), yield* rev(repo, b3), yield* rev(repo, b2)],
      )
      yield* git(repo, ["push", "-q", "origin", `${b2}:refs/heads/master`])
      yield* update(two.id, { status: "done" })
      yield* restacked(three.id)
      const t3b = yield* reload(three.id)
      eq(
        [t3b.restack, t3b.base_branch, stackState(yield* projectRows(p), t3b), yield* own(repo, "origin/master", t3b.branch ?? "")],
        [null, "master", "merged", ["Three"]],
      )
    }),
    20_000,
  )

  test(
    "a restack that conflicts is left to the agent, then to the user; once it's done, the next run's end finishes it",
    Effect.gen(function* () {
      const { p, repo, low, up } = yield* twoLevels(true, "low.txt")
      yield* change(up.id, { status: "in_review" })
      const head = yield* rev(repo, up.branch ?? "")
      yield* git(repo, ["fetch", "-q", "origin"])
      const wt = `${yield* tempDir}/wt`
      yield* git(repo, ["worktree", "add", "-q", "--detach", wt, "origin/master"])
      yield* commitFile(wt, "low.txt", "Low, as merged\n", "Low (#1)", ["origin", "HEAD:refs/heads/master"])
      yield* update(low.id, { status: "done" })
      yield* restacked(up.id)
      let t = yield* reload(up.id)
      eq([t.restack, yield* rev(repo, up.branch ?? ""), yield* git(up.worktree_path ?? "", ["status", "--porcelain"])], ["conflict", head, ""])
      const asked = yield* M.lastPrompt(up.id)
      assert.match(asked, /couldn't restack its branch .* onto `master` itself: its commits conflict with it/)
      assert.include(asked, startRef(up.id))
      yield* (yield* Restack).afterRun(up.id)
      yield* restacked(up.id)
      t = yield* reload(up.id)
      assert.strictEqual(t.status, "needs_attention")
      assert.match(t.attention_reason ?? "", /Couldn't restack it onto master: its commits conflict with it/)
      assert.isTrue(stackWaits(yield* projectRows(p), t))
      const uwt = up.worktree_path ?? ""
      yield* git(uwt, ["fetch", "-q", "origin"])
      yield* git(uwt, ["reset", "-q", "--hard", "origin/master"])
      yield* commitFile(uwt, "low.txt", "Up\n", "Up", ["-f", "origin", up.branch ?? ""])
      yield* (yield* Restack).afterRun(up.id)
      yield* restacked(up.id)
      t = yield* reload(up.id)
      eq([t.restack, t.base_branch], [null, "master"])
    }),
    20_000,
  )

  it.effect.each(["remote ahead", "uncommitted"] as const)("a restack with its branch's remote %s is left to the agent", (how) =>
    M.board(
      Effect.gen(function* () {
        const { repo, remote, low, up } = yield* twoLevels()
        const head = yield* rev(repo, up.branch ?? "")
        if (how === "remote ahead") {
          const other = `${yield* tempDir}/other`
          yield* git(yield* tempDir, ["clone", "-q", "-b", up.branch ?? "", remote, other])
          yield* commitFile(other, "more.txt", "more\n", "More", ["origin", up.branch ?? ""])
        } else yield* write(up.worktree_path ?? "", "up.txt", "changed\n")
        const remoteHead = yield* rev(remote, up.branch ?? "")
        yield* squashDone(repo, low, up.id)
        assert.strictEqual((yield* reload(up.id)).restack, "conflict")
        assert.include(yield* M.lastPrompt(up.id), how === "remote ahead" ? "has commits that aren't in" : "uncommitted changes")
        eq([yield* rev(repo, up.branch ?? ""), yield* rev(remote, up.branch ?? "")], [head, remoteHead])
      }),
    ),
  )

  test(
    "a level with no remote is restacked here",
    Effect.gen(function* () {
      const { repo, low, up } = yield* twoLevels(false)
      yield* git(repo, ["merge", "-q", "--squash", low.branch ?? ""])
      yield* git(repo, ["commit", "-q", "-m", "Low (squashed)"])
      yield* update(low.id, { status: "done" })
      yield* restacked(up.id)
      const t = yield* reload(up.id)
      eq([t.restack, t.base_branch, yield* own(repo, "master", t.branch ?? "")], [null, "master", ["Up"]])
    }),
  )

  test(
    "a level whose agent is running is restacked when its run ends",
    Effect.gen(function* () {
      const { repo, low, up } = yield* twoLevels()
      yield* change(up.id, { running: true })
      yield* squashDone(repo, low, up.id)
      assert.strictEqual((yield* reload(up.id)).restack, "due")
      yield* change(up.id, { running: false })
      yield* (yield* Restack).afterRun(up.id)
      yield* restacked(up.id)
      const t = yield* reload(up.id)
      eq([t.restack, t.base_branch], [null, "master"])
    }),
  )

  test(
    "a waiting level merges once restacked, and its agent's prompt reflects the new base",
    Effect.gen(function* () {
      const { repo, low, up } = yield* twoLevels()
      const told = Effect.flatMap(Prompts, (prompts) => prompts.system(up.id, { codex: false, permission_mode: "default" }))
      let text = yield* told
      assert.include(text, `\`${low.branch}\` is that task's branch`)
      assert.include(text, "It lands after that task, on its own")
      yield* change(up.id, { status: "in_review" })
      yield* update(up.id, { status: "ready_for_merge" })
      yield* restacked(up.id)
      assert.strictEqual(yield* M.lastPrompt(up.id), "")
      assert.include(yield* M.notices(up.id), "Waits for X-1, which it lands after, to be merged")
      yield* squashDone(repo, low, up.id)
      const t = yield* reload(up.id)
      eq([t.restack, t.base_branch], [null, "master"])
      assert.match(yield* M.lastPrompt(up.id), /Merge branch `[^`]+` into `master`\. This task landed after X-1, which is merged: its branch was restacked/)
      text = yield* told
      assert.notInclude(text, "is that task's branch")
      assert.notInclude(text, "don't merge this task into that task's branch")
      assert.include(text, "branched from `master`")
    }),
  )

  test(
    "a restack due when the server stopped is done after a restart",
    Effect.gen(function* () {
      const { repo, low, up } = yield* twoLevels()
      yield* squashMerge(repo, low)
      yield* change(low.id, { status: "done", resolution: "done" })
      yield* change(up.id, { restack: "due" })
      yield* (yield* Restack).resume
      yield* restacked(up.id)
      const t = yield* reload(up.id)
      eq([t.restack, t.base_branch, yield* own(repo, "origin/master", t.branch ?? "")], [null, "master", ["Up"]])
    }),
  )

  test(
    "a waiting level can be talked to without holding a merge slot",
    Effect.gen(function* () {
      const { p, up } = yield* twoLevels()
      yield* change(up.id, { status: "in_review" })
      yield* update(up.id, { status: "ready_for_merge" })
      yield* (yield* Runs).send(up.id, { text: "a question", source: "user" }).pipe(Effect.orDie)
      const t = yield* reload(up.id)
      eq([t.status, t.merging, t.remerge, activeMerge(yield* projectRows(p), null, new Set())], ["in_progress", false, true, null])
      assert.include(
        yield* M.notices(up.id),
        "Out of Ready for merge while its agent works: it goes back to waiting for the task it lands after when it's done",
      )
      yield* restacked(up.id)
    }),
  )
})

describe("where held tasks go now", () => {
  it.effect.each(["closed", "deleted"] as const)("levels on a %s level go where it was going, without its commits", (how) =>
    M.board(
      Effect.gen(function* () {
        const { p, repo, remote, low, up } = yield* twoLevels()
        const top = yield* level(p, "Top", "top.txt", up)
        yield* change(up.id, { status: "in_review" })
        if (how === "closed") yield* update(low.id, { status: "done", resolution: "wont_fix" })
        else yield* (yield* TaskDeletion).delete(low.id, { deleteBranch: false }, Actor.user).pipe(Effect.orDie)
        yield* restacked(up.id)
        let t = yield* reload(up.id)
        eq(
          [t.status, stackState(yield* projectRows(p), t), mergeHeld(yield* projectRows(p), t), (yield* reload(top.id)).status],
          ["needs_attention", how, true, "todo"],
        )
        assert.match(
          t.attention_reason ?? "",
          how === "closed" ? /X-1, which this task lands after, was closed without being merged/ : /X-1, which this task lands after, was deleted/,
        )
        yield* (yield* MergeTargets).setTarget(up.id, "onward").pipe(Effect.orDie)
        yield* restacked(up.id, top.id)
        t = yield* reload(up.id)
        eq([t.status, t.restack, t.base_branch, t.start_from?.type, mergeHeld(yield* projectRows(p), t)], ["in_review", null, "master", "commit", false])
        eq(
          [yield* own(repo, "master", t.branch ?? ""), yield* rev(remote, t.branch ?? ""), yield* own(repo, "master", top.branch ?? "")],
          [["Up"], yield* rev(repo, t.branch ?? ""), ["Up", "Top"]],
        )
      }),
    ),
  )

  test(
    "a level on a closed level can take its place; or they all close too",
    Effect.gen(function* () {
      const { project: p, repo } = yield* M.initProject({ key: "X", withRemote: true })
      const low = yield* level(p, "Low", "low.txt", null)
      const [a, b] = [yield* level(p, "A", "a.txt", low), yield* level(p, "B", "b.txt", low)]
      yield* update(low.id, { status: "done", resolution: "not_done" })
      yield* restacked(a.id, b.id)
      const targets = yield* MergeTargets
      assert.include(M.failure(yield* Effect.exit(targets.setTarget(b.id, low.id))), "must be one of the open tasks that are stacked on X-1")
      yield* targets.setTarget(b.id, a.id).pipe(Effect.orDie)
      yield* restacked(a.id, b.id)
      const [ta, tb] = [yield* reload(a.id), yield* reload(b.id)]
      eq([ta.restack, ta.base_branch, tb.restack, tb.base_branch, tb.start_from], [null, "master", null, a.branch, { type: "task", task_id: a.id }])
      eq(
        [yield* own(repo, "master", a.branch ?? ""), yield* own(repo, "master", b.branch ?? ""), stackState(yield* projectRows(p), tb)],
        [["A"], ["A", "B"], "open"],
      )
      assert.include(yield* M.notices(a.id), "Takes X-1's place: goes to master now")
      assert.include(M.failure(yield* Effect.exit(targets.setTarget(b.id, "onward"))), "there's nothing to choose")
    }),
    20_000,
  )

  test(
    "a closed level below can close the levels on it too",
    Effect.gen(function* () {
      const { low, up } = yield* twoLevels(false)
      yield* update(low.id, { status: "done", resolution: "wont_fix" })
      yield* restacked(up.id)
      yield* (yield* MergeTargets).setTarget(up.id, "close").pipe(Effect.orDie)
      const t = yield* reload(up.id)
      eq([t.status, t.resolution], ["done", "wont_fix"])
      assert.include(yield* M.notices(up.id), "Closed as X-1 was")
    }),
  )

  test(
    "closing the target holds the tasks merging into it until the user says where they go",
    Effect.gen(function* () {
      const { project: p, repo } = yield* M.initProject({ key: "X", withRemote: false })
      const target = yield* level(p, "Target", "t.txt", null, false)
      const made = yield* (yield* Tasks).create({ project_id: p.id, title: "A", merges_into: target.key }, Actor.user).pipe(Effect.orDie)
      const a = yield* (yield* Worktrees).setup(made.id).pipe(Effect.orDie)
      eq([a.base_branch, yield* git(repo, ["config", `branch.${a.branch}.gh-merge-base`])], [target.branch, target.branch])
      yield* change(a.id, { status: "in_review" })
      yield* update(target.id, { status: "done", resolution: "wont_fix" })
      yield* restacked(a.id)
      let t = yield* reload(a.id)
      const msg = "X-1, which this task merges into, was closed without being merged: choose where it merges now"
      eq([t.status, t.attention_reason], ["needs_attention", msg])
      assert.include(yield* M.notices(a.id), msg)
      yield* (yield* MergeTargets).setTarget(a.id, "onward").pipe(Effect.orDie)
      t = yield* reload(a.id)
      eq([t.status, t.merges_into, t.base_branch, t.carries], ["in_review", null, null, { key: "X-1", commit: yield* rev(repo, startRef(a.id)) }])
      assert.include(yield* M.notices(a.id), "Merges into master now, instead of X-1")
      assert.strictEqual(yield* git(repo, ["config", "--default", "", `branch.${a.branch}.gh-merge-base`]), "")
    }),
  )
})

describe("a whole stack's merge", () => {
  test(
    "moves every open level of the main line to Ready for merge bottom first, as one run, once each is through review",
    Effect.gen(function* () {
      const { project: p } = yield* M.initProject({ key: "X", withRemote: false })
      const a = yield* level(p, "A", "a.txt", null, false)
      const b = yield* level(p, "B", "b.txt", a, false)
      const c = yield* level(p, "C", "c.txt", b, false)
      const targets = yield* MergeTargets
      assert.include(M.failure(yield* Effect.exit(targets.mergeStack(b.id))), `The stack can't merge yet: "A" isn't started`)
      for (const t of [a, b, c]) yield* change(t.id, { status: "in_review" })
      yield* change(c.id, {
        review: { thread_id: c.id, state: "issues", head: "x", summary: null, issues: [], fixes: 0, extra_rounds: 0, updated_at: c.created_at, reviewers: [] },
      })
      assert.include(M.failure(yield* Effect.exit(targets.mergeStack(a.id))), `"C"'s review found issues`)
      yield* change(c.id, { review: null })
      const moved = yield* targets.mergeStack(c.id).pipe(Effect.orDie)
      eq(
        moved.map((t) => t.id),
        [a.id, b.id, c.id],
      )
      const run = moved[0]?.stack_run ?? null
      assert.isNotNull(run)
      assert.isTrue(moved.every((t) => t.status === "ready_for_merge" && t.merging && t.stack_run === run))
      assert.isTrue((moved[1]?.position ?? 0) > (moved[0]?.position ?? 0) && (moved[2]?.position ?? 0) > (moved[1]?.position ?? 0))
      assert.include(yield* M.notices(a.id), "Merging with its stack: 3 levels, bottom first, with nothing else merging between them")
      yield* restacked(a.id)
      assert.include(yield* M.lastPrompt(a.id), "the 2 levels above it merge right after this one")
      assert.include(M.failure(yield* Effect.exit(targets.mergeStack(a.id))), "The stack can't merge yet")
      const lone = yield* level(p, "Lone", "lone.txt", null, false)
      assert.include(M.failure(yield* Effect.exit(targets.mergeStack(lone.id))), "the task isn't in a stack")
    }),
  )
})
