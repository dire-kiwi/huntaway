import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option, Stream } from "effect"
import { SqlClient } from "effect/sql"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import type { Task, TaskId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Events } from "../platform/Events.ts"
import { RunDir } from "../runs/RunDir.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Git } from "./Git.ts"
import * as H from "./tests/helpers.ts"
import { folderName, Worktrees } from "./Worktrees.ts"
import type { Removal } from "./Worktrees.ts"
import { removableByHand, uncommitted } from "./worktree/remove.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const teardown = (id: TaskId, force: boolean, deleteBranch: boolean) => Effect.flatMap(Worktrees, (w) => w.teardown(id, { force, deleteBranch }))
const repoOnMaster = (gitignore: string | null = null) =>
  Effect.flatMap(tempDir, (d) => H.initRepo(`${d}/repo`, gitignore === null ? undefined : { ".gitignore": gitignore }))
const done = (id: TaskId) => H.setColumns(id, { status: "done" })

const nextState = Effect.fnUntraced(function* (id: TaskId, state: Task["worktree_state"]) {
  const watch = yield* (yield* Events).watch(undefined)
  return yield* watch.live.pipe(
    Stream.filter((e) => e.type === "task" && e.task.id === id && e.task.worktree_state === state),
    Stream.take(1),
    Stream.runDrain,
    Effect.forkScoped,
  )
})

const raceWithSetup = <E, R>(repo: string, task: Task, action: Effect.Effect<unknown, E, R>) =>
  Effect.gen(function* () {
    const pipe = yield* H.fifo
    yield* H.write(`${repo}/.git/hooks/post-checkout`, `#!/bin/sh\ncat ${pipe.path} > /dev/null\n`)
    yield* H.sh("chmod", ["+x", `${repo}/.git/hooks/post-checkout`])
    const settingUp = yield* nextState(task.id, "setting_up")
    const setup = yield* Effect.forkScoped(Effect.result(H.setUp(task.id)))
    yield* Fiber.join(settingUp)
    const other = yield* Effect.forkScoped(action)
    yield* pipe.release
    yield* Fiber.join(setup)
    yield* Fiber.join(other)
  })

const mergedTask = Effect.gen(function* () {
  const ctx = yield* H.taskWithWork()
  yield* H.noFfMerge(ctx.repo, ctx.branch)
  yield* done(ctx.task.id)
  return ctx
})

const kept = (why: string): Removal => ({ _tag: "Kept", why })
const removed = (into: string): Removal => ({ _tag: "Removed", into })

describe("Worktrees", () => {
  it("names a worktree's folder after the task, or after the branch it had", () => {
    const project = { key: "WEB", former_keys: ["OLD"] }
    const cases: ReadonlyArray<readonly [Parameters<typeof folderName>[1], string]> = [
      [{ branch: null, title: "Fix the login!", number: 7 }, "7-fix-the-login"],
      [{ branch: null, title: "!!!", number: 7 }, "7"],
      [{ branch: "ia/old-3-first-name", title: "Renamed", number: 3 }, "3-first-name"],
      [{ branch: "ia/web-feature/x", title: "Y", number: 4 }, "4-y"],
      [{ branch: null, set_branch: "ia/web-5-the-set-2", title: "Renamed", number: 5 }, "5-the-set-2"],
      [{ branch: null, set_branch: "ia/api-2-the-set", title: "Renamed", number: 9 }, "9-api-2-the-set"],
      [{ branch: "ia/api-2-the-set", set_branch: "ia/api-2-the-set", title: "Renamed", number: 9 }, "9-api-2-the-set"],
    ]
    for (const [task, expected] of cases) assert.strictEqual(folderName(project, task), expected)
  })

  live("sets a worktree up on a branch of its own that tracks nothing, and says so", function* () {
    const repo = yield* repoOnMaster()
    const project = yield* H.projectOn(repo)
    const task = yield* H.setUp((yield* H.makeTask(project, "Fix it")).id)
    H.eq([task.worktree_state, task.branch, task.base_branch, task.worktree_path], ["ready", "ia/x-1-fix-it", "master", `${project.worktrees_root}/1-fix-it`])
    assert.strictEqual(yield* H.rev(task.worktree_path ?? ""), yield* H.rev(repo, "master"))
    assert.isFalse((yield* (yield* Git).run(task.worktree_path ?? "", ["rev-parse", "--abbrev-ref", "@{upstream}"])).ok)
    assert.include(yield* H.noticeTexts(task.id), `Worktree ready at ${task.worktree_path} on branch ia/x-1-fix-it (from master)`)
    assert.deepStrictEqual(yield* H.setUp(task.id), task)
  })

  live("keeps a worktree with commits on no branch unless forced", function* () {
    const { repo, task, wt } = yield* H.taskWithWork()
    yield* git(wt, ["checkout", "-q", "--detach"])
    yield* git(wt, ["commit", "-q", "--allow-empty", "-m", "on no branch"])
    const head = yield* H.rev(wt)
    assert.include(yield* H.failure(teardown(task.id, false, false)), "1 commit on no branch")
    assert.deepStrictEqual([yield* H.exists(wt), (yield* H.getTask(task.id)).worktree_state, yield* H.rev(wt)], [true, "ready", head])
    yield* teardown(task.id, true, false)
    assert.deepStrictEqual([yield* H.exists(wt), (yield* H.getTask(task.id)).worktree_state, yield* H.exists(repo)], [false, "none", true])
  })

  live("refuses to tear down uncommitted work unless forced, and deletes the branch when asked", function* () {
    const { repo, task, wt, branch } = yield* H.taskWithWork()
    yield* H.write(`${wt}/draft`, "uncommitted")
    assert.include(yield* H.failure(teardown(task.id, false, false)), "worktree has uncommitted changes:\n?? draft")
    const gone = yield* teardown(task.id, true, true)
    assert.deepStrictEqual([gone.worktree_state, gone.worktree_path, gone.branch], ["none", null, null])
    assert.isFalse((yield* (yield* Git).run(repo, ["rev-parse", "--verify", "--quiet", `refs/heads/${branch}`])).ok)
    const said = yield* H.noticeTexts(task.id)
    assert.include(said, `Deleted branch ${branch}`)
    assert.include(said, "Worktree removed")
  })

  live("a setup during a teardown waits for it and sets the worktree up again", function* () {
    const w = yield* Worktrees
    const { project, task, wt, branch } = yield* H.taskWithWork()
    const pipe = yield* H.fifo
    yield* H.updateProject(project.id, { teardown_script: `cat ${pipe.path} > /dev/null` })
    const tearingDown = yield* nextState(task.id, "tearing_down")
    const removing = yield* Effect.forkScoped(w.teardown(task.id, { force: false, deleteBranch: false }))
    yield* Fiber.join(tearingDown)
    const settingUp = yield* Effect.forkScoped(w.setup(task.id))
    yield* pipe.release
    yield* Fiber.join(removing)
    const setUpAgain = yield* Fiber.join(settingUp)
    const now = yield* H.getTask(task.id)
    assert.deepStrictEqual([now.worktree_state, now.worktree_path, now.branch, setUpAgain.worktree_path], ["ready", wt, branch, wt])
    assert.isTrue(yield* H.exists(`${wt}/a`), "set up again from its branch")
  })

  live("a task deleted while its worktree is set up leaves neither behind", function* () {
    const repo = yield* repoOnMaster()
    const task = yield* H.makeTask(yield* H.projectOn(repo), "Do it")
    yield* raceWithSetup(repo, task, (yield* TaskDeletion).delete(task.id, { deleteBranch: true }, Actor.user))
    assert.isTrue(Option.isNone(yield* Effect.option((yield* Tasks).get(task.id))))
    const worktrees = (yield* git(repo, ["worktree", "list", "--porcelain"])).split("\n").filter((l) => l.startsWith("worktree "))
    assert.deepStrictEqual(worktrees, [`worktree ${yield* git(repo, ["rev-parse", "--show-toplevel"])}`])
    assert.strictEqual(yield* git(repo, ["branch", "--list", "ia/*"]), "")
  })

  live("removes a done task's worktree once merged and clean, and sets it up again in the same folder", function* () {
    const w = yield* Worktrees
    const { repo, project, task, wt, branch } = yield* H.taskWithWork()
    const rm = w.removeIfMerged(task.id, true)
    assert.deepStrictEqual(yield* rm, kept("it isn't done"))
    yield* done(task.id)
    assert.deepStrictEqual(yield* rm, kept("its work isn't merged into master"))
    yield* H.noFfMerge(repo, branch)
    yield* git(repo, ["config", "status.showUntrackedFiles", "no"])
    yield* H.write(`${wt}/notes`, "n")
    assert.deepStrictEqual(yield* rm, kept("it has 1 uncommitted or untracked file"))
    yield* H.remove(`${wt}/notes`)
    yield* H.write(`${wt}/target/out`, "o")
    assert.deepStrictEqual(yield* rm, removed("master"))
    let t = yield* H.getTask(task.id)
    assert.deepStrictEqual([yield* H.exists(wt), t.status, t.worktree_state, t.branch], [false, "done", "none", branch])
    assert.deepStrictEqual(yield* rm, kept("it has no worktree"))

    yield* H.setColumns(task.id, { title: "Renamed", status: "in_progress" })
    t = yield* H.setUp(task.id)
    assert.deepStrictEqual([t.worktree_path, yield* (yield* Git).currentBranch(wt)], [wt, branch])

    const other = yield* H.setUp((yield* H.makeTask(project, "Other")).id)
    assert.deepStrictEqual(yield* w.removeMerged(project.id), [])
    yield* done(task.id)
    H.eq(
      (yield* w.removeMerged(project.id)).map((r) => [r.task_id, r.removed, r.detail]),
      [[task.id, true, "merged into master"]],
    )
    assert.deepStrictEqual([yield* H.exists(wt), yield* H.exists(other.worktree_path ?? "")], [false, true])
  })

  live("a branch merged upstream counts as merged", function* () {
    const w = yield* Worktrees
    const root = yield* tempDir
    const repo = `${root}/repo`
    yield* H.gits(root, `init -q --bare -b master ${root}/origin`, `clone -q ${root}/origin ${repo}`)
    yield* H.gits(repo, "commit -q --allow-empty -m init", "push -q -u origin master")
    const project = yield* H.projectOn(repo)
    const task = yield* H.setUp((yield* H.makeTask(project, "Do it")).id)
    const [wt, branch] = [task.worktree_path ?? "", task.branch ?? ""]
    yield* H.gits(wt, "commit -q --allow-empty -m work", `push -q origin ${branch}`)
    yield* done(task.id)
    assert.deepStrictEqual(yield* w.removeIfMerged(task.id, true), kept("its work isn't merged into master"))
    yield* git(root, ["clone", "-q", `${root}/origin`, `${root}/other`])
    yield* H.noFfMerge(`${root}/other`, `origin/${branch}`)
    yield* git(`${root}/other`, ["push", "-q", "origin", "master"])
    const [result] = yield* w.removeMerged(project.id)
    assert.deepStrictEqual([result?.removed, result?.detail, yield* H.exists(wt)], [true, "merged into origin/master", false])
  })

  live("a folder in the worktree's way is neither adopted nor removed", function* () {
    const g = yield* Git
    const repo = yield* repoOnMaster()
    const project = yield* H.projectOn(repo)
    const task = yield* H.makeTask(project, "fix it")
    const wt = `${project.worktrees_root}/${folderName(project, task)}`
    yield* H.write(`${wt}/precious`, "mine")
    assert.include(yield* H.failure(H.setUp(task.id)), "in the way")
    const t = yield* H.getTask(task.id)
    assert.deepStrictEqual([yield* H.read(`${wt}/precious`), t.worktree_state, t.worktree_path], ["mine", "error", null])
    assert.include(yield* H.noticeTexts(task.id), "Worktree setup failed")

    const checkout = `${project.worktrees_root}/checkout`
    yield* git(repo, ["clone", "-q", repo, checkout])
    for (const [path, ok, label] of [
      [wt, true, "stray folder"],
      [repo, false, "the repository"],
      [repo.slice(0, repo.lastIndexOf("/")), false, "outside worktrees"],
      [project.worktrees_root, false, "worktrees root"],
      [checkout, false, "another main checkout"],
    ] as const) {
      assert.strictEqual(yield* removableByHand(g, project, repo, path), ok, label)
    }
  })

  live("a worktree of another project's task isn't taken over", function* () {
    const repo = yield* repoOnMaster()
    const a = yield* H.projectOn(repo, { key: "X" })
    const b = yield* H.projectOn(repo, { key: "Y", profile_id: a.profile_id })
    yield* H.updateProject(b.id, { worktrees_root: a.worktrees_root })
    const ta = yield* H.setUp((yield* H.makeTask(a, "Fix it")).id)
    yield* H.write(`${ta.worktree_path}/work`, "uncommitted")
    const tb = yield* H.makeTask(b, "Fix it")
    assert.include(yield* H.failure(H.setUp(tb.id)), "in the way")
    assert.deepStrictEqual([(yield* H.getTask(tb.id)).worktree_path, yield* H.read(`${ta.worktree_path}/work`)], [null, "uncommitted"])
    yield* H.setColumns(ta.id, { worktree_state: "setting_up" })
    assert.strictEqual((yield* H.setUp(ta.id)).worktree_path, ta.worktree_path)
  })

  live("a branch left by another task isn't taken over", function* () {
    const repo = yield* repoOnMaster()
    yield* H.gits(repo, "branch ia/x-1-fix-it", "commit -q --allow-empty -m theirs", "branch -f ia/x-1-fix-it HEAD", "reset -q --hard HEAD~1")
    const theirs = yield* H.rev(repo, "ia/x-1-fix-it")
    const t = yield* H.setUp((yield* H.makeTask(yield* H.projectOn(repo), "Fix it")).id)
    assert.deepStrictEqual([t.branch, (t.worktree_path ?? "").endsWith("1-fix-it-2"), yield* H.rev(repo, "ia/x-1-fix-it")], ["ia/x-1-fix-it-2", true, theirs])
    yield* H.setColumns(t.id, { worktree_state: "setting_up" })
    assert.strictEqual((yield* H.setUp(t.id)).branch, "ia/x-1-fix-it-2")
  })

  live("deleting a project waits for a worktree being set up", function* () {
    const repo = yield* repoOnMaster()
    const project = yield* H.projectOn(repo)
    const task = yield* H.makeTask(project, "Fix it")
    yield* raceWithSetup(repo, task, (yield* Worktrees).deleteProject(project.id))
    assert.isFalse(yield* H.exists(`${project.worktrees_root}/1-fix-it`), "its worktree was left behind")
    assert.strictEqual(yield* git(repo, ["branch", "--list", "--format=%(refname:short)", "ia/*"]), "ia/x-1-fix-it")
  })

  live("deleting a profile removes its projects' worktrees first, keeping their branches", function* () {
    const { repo, project, task, wt, branch } = yield* H.taskWithWork()
    yield* H.write(`${wt}/draft`, "uncommitted")
    yield* (yield* Worktrees).deleteProfile(project.profile_id)
    assert.isFalse(yield* H.exists(wt))
    assert.isTrue(Option.isNone(yield* Effect.option((yield* Tasks).get(task.id))))
    assert.strictEqual(yield* git(repo, ["branch", "--list", "--format=%(refname:short)", "ia/*"]), branch)
    assert.strictEqual((yield* git(repo, ["worktree", "list", "--porcelain"])).split("\n").filter((l) => l.startsWith("worktree ")).length, 1)
  })

  live("keeps what the teardown script leaves", function* () {
    const w = yield* Worktrees
    const { project, task, wt } = yield* mergedTask
    yield* H.updateProject(project.id, { teardown_script: "printf backup > notes" })
    assert.include(yield* H.failure(w.removeIfMerged(task.id, true)), "notes")
    assert.deepStrictEqual([yield* H.read(`${wt}/notes`), (yield* H.getTask(task.id)).worktree_state], ["backup", "ready"])
    yield* H.remove(`${wt}/notes`)
    const [result] = yield* w.removeMerged(project.id)
    assert.isFalse(result?.removed)
    assert.include(result?.detail, "teardown script left uncommitted changes")
  })

  live("keeps it while a reviewer works in it", function* () {
    const [w, sql] = [yield* Worktrees, yield* SqlClient.SqlClient]
    const { project, task, wt } = yield* mergedTask
    const reviewer = yield* H.makeTask(project, "Review", { use_worktree: false })
    yield* sql`UPDATE tasks SET kind = 'review', parent_id = ${task.id}, running = 1 WHERE id = ${reviewer.id}`.pipe(Effect.orDie)
    H.eq([yield* w.agentInWorktree(task.id), yield* w.removeIfMerged(task.id, true), yield* H.exists(wt)], [true, kept("an agent is working in it"), true])
    assert.strictEqual((yield* Effect.flip(w.teardown(task.id, { idle: true, force: true, deleteBranch: false })))._tag, "AgentInWorktree")
    yield* sql`UPDATE tasks SET running = 0 WHERE id = ${reviewer.id}`.pipe(Effect.orDie)
    assert.deepStrictEqual(yield* w.removeIfMerged(task.id, true), removed("master"))
  })

  live("keeps changes git status is told to skip", function* () {
    const [w, g, fs] = [yield* Worktrees, yield* Git, yield* FileSystem.FileSystem]
    const { project, task, wt } = yield* mergedTask
    const rm = w.removeIfMerged(task.id, true)
    yield* H.gits(wt, "update-index --assume-unchanged a", "update-index --skip-worktree .gitignore")
    assert.strictEqual(yield* uncommitted(g, fs, wt), "")
    for (const [file, mark] of [
      ["a", "assume-unchanged"],
      [".gitignore", "skip-worktree"],
    ] as const) {
      yield* H.write(`${wt}/${file}`, "local edit")
      assert.include(yield* uncommitted(g, fs, wt), `${file} (marked ${mark})`)
      H.eq([yield* rm, yield* H.read(`${wt}/${file}`)], [kept("it has 1 uncommitted or untracked file"), "local edit"])
      yield* H.gits(wt, `update-index --no-${mark} ${file}`, `checkout -- ${file}`)
    }
    yield* git(wt, ["update-index", "--assume-unchanged", "a"])
    yield* H.write(`${wt}/a`, "local edit")
    const [result] = yield* w.removeMerged(project.id)
    H.eq([result?.removed, result?.detail], [false, "it has 1 uncommitted or untracked file"])
    yield* H.gits(wt, "update-index --no-assume-unchanged a", "checkout -- a", "update-index --skip-worktree a")
    yield* H.remove(`${wt}/a`)
    assert.deepStrictEqual(yield* rm, removed("master"))
  })

  live("keeps a marked file whose executable bit changed, by hand or by the teardown script", function* () {
    const [w, g, fs] = [yield* Worktrees, yield* Git, yield* FileSystem.FileSystem]
    const { project, task, wt } = yield* mergedTask
    const sweep = Effect.map(w.removeMerged(project.id), ([r]) => [r?.removed, r?.detail])
    yield* git(wt, ["update-index", "--assume-unchanged", "a"])
    yield* H.sh("chmod", ["755", `${wt}/a`])
    assert.deepStrictEqual(yield* sweep, [false, "it has 1 uncommitted or untracked file"])
    yield* H.sh("chmod", ["644", `${wt}/a`])
    assert.strictEqual(yield* uncommitted(g, fs, wt), "")
    yield* H.updateProject(project.id, { teardown_script: "chmod +x a" })
    assert.include(yield* H.failure(w.removeIfMerged(task.id, true)), "a (marked assume-unchanged)")
    assert.strictEqual((yield* H.getTask(task.id)).worktree_state, "ready")
  })

  live("repairs a worktree left half set up or half removed by a server that stopped", function* () {
    const { project, task, wt } = yield* H.taskWithWork()
    const [other, gone] = [yield* H.makeTask(project, "Other"), yield* H.makeTask(project, "Gone")]
    yield* H.setColumns(task.id, { worktree_state: "tearing_down" })
    yield* H.setColumns(other.id, { worktree_state: "setting_up" })
    yield* H.setColumns(gone.id, { worktree_state: "tearing_down", worktree_path: `${wt}-gone` })
    yield* (yield* Worktrees).recover
    const [o, g] = [yield* H.getTask(other.id), yield* H.getTask(gone.id)]
    H.eq(
      [(yield* H.getTask(task.id)).worktree_state, o.worktree_state, o.worktree_error, g.worktree_state, g.worktree_path],
      ["ready", "error", "the server stopped while the worktree was being set up", "none", null],
    )
  })
})

const launch = (id: TaskId, text: string) =>
  Effect.gen(function* () {
    const runs = yield* Runs
    yield* runs.send(id, { text, source: "user" }).pipe(Effect.orDie)
    yield* runs.launched(id)
    const latest = yield* (yield* RunRepo).latest(id)
    return Option.isSome(latest) ? yield* (yield* RunDir).spec(latest.value.id) : null
  })

describe("a run's launch", () => {
  live("sets the task's worktree up first, and its agent works there", function* () {
    const task = yield* H.makeTask(yield* H.projectOn(yield* repoOnMaster()), "Fix it")
    assert.isTrue(task.use_worktree)
    const spec = yield* launch(task.id, "hello")
    const t = yield* H.getTask(task.id)
    assert.deepStrictEqual([t.worktree_state, t.branch, spec?.cwd], ["ready", "ia/x-1-fix-it", t.worktree_path])
    assert.include(yield* H.noticeTexts(task.id), "Setting up worktree…")
  })

  live("a task with a work folder of its own works there, not in a worktree", function* () {
    const repo = yield* repoOnMaster()
    const task = yield* H.makeTask(yield* H.projectOn(repo), "Notes")
    const own = `${repo}-old-board/documents/${task.id}`
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET work_dir = ${own}, use_worktree = 0 WHERE id = ${task.id}`
    assert.deepStrictEqual([(yield* launch(task.id, "hello"))?.cwd, (yield* H.getTask(task.id)).worktree_state], [own, "none"])
  })

  live("a setup that fails fails the launch", function* () {
    const project = yield* H.projectOn(yield* repoOnMaster())
    const task = yield* H.makeTask(project, "Fix it")
    yield* H.write(`${project.worktrees_root}/1-fix-it/precious`, "mine")
    assert.deepStrictEqual([yield* launch(task.id, "hello"), (yield* H.getTask(task.id)).worktree_state], [null, "error"])
    assert.include(yield* H.noticeTexts(task.id), "Worktree setup failed")
  })

  live("a review thread works in its task's worktree, and doesn't start before that's set up", function* () {
    const project = yield* H.projectOn(yield* repoOnMaster())
    const [task, reviewer] = [yield* H.makeTask(project, "Fix it"), yield* H.makeTask(project, "Review", { use_worktree: false })]
    yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET kind = 'review', parent_id = ${task.id} WHERE id = ${reviewer.id}`.pipe(Effect.orDie)
    assert.strictEqual(yield* launch(reviewer.id, "review it"), null, "the task's worktree isn't set up")
    const set = yield* H.setUp(task.id)
    assert.strictEqual((yield* launch(reviewer.id, "review it"))?.cwd, set.worktree_path)
  })
})
