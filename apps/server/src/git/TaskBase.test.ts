import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Ref } from "effect"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import type { NewTask, Project, Task, TaskId } from "@huntaway/contracts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Git } from "./Git.ts"
import { GitHubAccess, GitHubUnavailable, noGitHubStacks } from "./GitHubAccess.ts"
import type { GitHubAccessShape, PullRequestView } from "./GitHubAccess.ts"
import { Restack } from "./Restack.ts"
import { startRef, TaskBase } from "./TaskBase.ts"
import type { TaskBaseOptions } from "./TaskBase.ts"
import * as H from "./tests/helpers.ts"
import { Worktrees } from "./Worktrees.ts"
import { isGithubCom, remoteRepo } from "./worktree/remote.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const boardWith = (github: GitHubAccessShape | null, options: TaskBaseOptions = {}) =>
  Layer.fresh(Worktrees.layer).pipe(
    Layer.provideMerge(Layer.fresh(TaskBase.layerWith({ sshConfig: "/dev/null", ...options }))),
    Layer.provideMerge(github === null ? GitHubAccess.layerNone : Layer.succeed(GitHubAccess, GitHubAccess.of(github))),
    Layer.provideMerge(TestBoard()),
  )
const run = <A, E>(effect: Effect.Effect<A, E, H.BoardEnv>, github: GitHubAccessShape | null = null, options: TaskBaseOptions = {}) =>
  effect.pipe(Effect.scoped, Effect.provide(boardWith(github, options)))
const live = H.makeTest("live", (e) => run(e))
const mw = (branch: "ok" | "gone", worktree: "ok" | "gone", commits: number | null, uncommitted: number | null) => ({
  base: "master",
  branch,
  worktree,
  commits,
  uncommitted,
})
const teardownBranch = (id: TaskId) => Effect.flatMap(Worktrees, (w) => w.teardown(id, { force: true, deleteBranch: true }))
const liveEach = <V>(name: string, values: ReadonlyArray<V>, f: (v: V) => Generator<H.BoardEff, void, never>, timeout?: number) =>
  it.live(name, () => Effect.forEach(values, (v) => run(Effect.gen(() => f(v))), { concurrency: 1 }), timeout)

const started = (project: Project, title: string, more?: Partial<NewTask>) => Effect.flatMap(H.makeTask(project, title, more), (t) => H.setUp(t.id))
const startCommit = (project: Project, title: string, file: string, more?: Partial<NewTask>) =>
  Effect.gen(function* () {
    const t = yield* started(project, title, more)
    const tip = yield* H.commitFile(t.worktree_path ?? "", file)
    return { t, wt: t.worktree_path ?? "", branch: t.branch ?? "", tip }
  })
const done = (id: TaskId) =>
  Effect.andThen(
    H.setColumns(id, { status: "done" }),
    Effect.flatMap(Reactor, (r) => r.idle),
  )
const squashDone = (dir: string, task: Task, message: string) => Effect.andThen(H.squashMerge(dir, task.branch ?? "", message), done(task.id))
const log = (id: TaskId) => Effect.map(H.noticeTexts(id), (xs) => xs.join("\n"))
const diff = (id: TaskId) => Effect.flatMap(TaskBase, (b) => b.diff(id)).pipe(Effect.orDie)
const changedFiles = (id: TaskId) =>
  Effect.map(diff(id), (d) =>
    (d.patch ?? "")
      .split("\n")
      .filter((l) => l.startsWith("+++ b/"))
      .map((l) => l.slice("+++ b/".length)),
  )
const hasWork = (task: Task) => Effect.flatMap(TaskBase, (b) => b.hasWorkToMerge(task))
const mergeWork = (id: TaskId) => Effect.flatMap(H.getTask(id), (t) => Effect.flatMap(TaskBase, (b) => b.mergeWork(t)))
const pushBranch = (dir: string, remote: string, branch: string, file: string, opts: { readonly from?: string; readonly refspec?: string } = {}) =>
  Effect.gen(function* () {
    yield* git(dir, ["checkout", "-q", "-b", branch, ...(opts.from === undefined ? [] : [opts.from])])
    const sha = yield* H.commitFile(dir, file)
    yield* git(dir, ["push", "-q", remote, opts.refspec ?? branch])
    return sha
  })

const stackingRepo = Effect.gen(function* () {
  const root = yield* tempDir
  const [repo, other] = [`${root}/repo`, `${root}/other`]
  yield* git(root, ["init", "-q", "--bare", "-b", "master", `${root}/origin`])
  yield* git(root, ["clone", "-q", `${root}/origin`, repo])
  yield* H.commitFile(repo, "notes")
  yield* git(repo, ["push", "-q", "-u", "origin", "master"])
  yield* git(root, ["clone", "-q", `${root}/origin`, other])
  return { root, repo, other, project: yield* H.projectOn(repo) }
})

const addUpstream = (root: string, repo: string) =>
  Effect.gen(function* () {
    const up = `${root}/upstream`
    yield* git(root, ["clone", "-q", "--bare", `${root}/origin`, up])
    yield* H.gits(
      repo,
      `remote add upstream ${up}`,
      "remote set-url --push origin git@github.com:o/origin.git",
      "remote set-url --push upstream git@github.com:o/upstream.git",
      "fetch -q upstream",
      "branch -q -u upstream/master master",
    )
    return up
  })

const githubRepo = (url: string) => {
  const r = remoteRepo(url)
  return r !== null && isGithubCom(r[0]) ? r[1] : null
}

describe("remotes", () => {
  it("reads GitHub remotes", () => {
    const ok =
      "git@github.com:o/r.git|github.com:o/r|https://github.com/o/r|https://github.com/o/r.git/|https://x:token@github.com/o/r.git|ssh://git@ssh.github.com:443/o/r.git|git://GitHub.com/o/r"
    const bad = "git@gitlab.com:o/r.git|https://example.com/github.com/o/r|/srv/git/o/r.git|./github.com:o/r|https://github.com/o|https://github.com/o/r/pull/1"
    for (const url of ok.split("|")) assert.strictEqual(githubRepo(url), "o/r", url)
    for (const url of bad.split("|")) assert.strictEqual(githubRepo(url), null, url)
  })

  live("finds the GitHub remote pull requests go to", function* () {
    const base = yield* TaskBase
    const repo = yield* H.initRepo(yield* tempDir, undefined, { commit: false })
    assert.strictEqual(yield* base.github(repo, "master"), null)
    const steps: ReadonlyArray<readonly [ReadonlyArray<string>, string | null, { readonly remote: string; readonly repo: string } | null]> = [
      [["remote", "add", "history", "git@github.com:o/history.git"], "master", { remote: "history", repo: "o/history" }],
      [["remote", "add", "origin", "https://github.com/o/r.git"], "master", { remote: "origin", repo: "o/r" }],
      [[], null, { remote: "origin", repo: "o/r" }],
      [["config", "branch.master.remote", "history"], "master", { remote: "history", repo: "o/history" }],
      [["remote", "set-url", "history", "git@gitlab.com:o/history.git"], "master", null],
      [["remote", "set-url", "--push", "history", "git@github.com:o/mirror.git"], "master", { remote: "history", repo: "o/mirror" }],
      [["remote", "set-url", "--push", "origin", "git@gitlab.com:o/r.git"], null, null],
    ]
    for (const [args, branch, expected] of steps) {
      if (args.length > 0) yield* git(repo, args)
      assert.deepStrictEqual(yield* base.github(repo, branch), expected)
    }
  })

  it.live("an SSH host alias is the host it stands for", () =>
    Effect.gen(function* () {
      const dir = yield* tempDir
      const config = `${dir}/ssh_config`
      yield* H.write(config, "Host github-work\n  HostName github.com\n  IdentityFile ~/.ssh/work\nHost ghe\n  HostName GHE.acme.com\n")
      return yield* run(
        Effect.gen(function* () {
          const base = yield* TaskBase
          const repo = yield* H.initRepo(`${dir}/repo`, undefined, { commit: false })
          yield* git(repo, ["remote", "add", "origin", "git@github-work:o/r.git"])
          assert.deepStrictEqual([yield* base.pushRepo(repo, null), (yield* base.github(repo, null))?.repo], [["github.com", "o/r"], "o/r"])
          for (const [url, expectedPush, expectGh] of [
            ["ssh://git@ghe/o/r.git", ["ghe.acme.com", "o/r"], null],
            ["https://github-work/o/r.git", ["github-work", "o/r"], undefined],
            ["git@gitlab.com:o/r.git", ["gitlab.com", "o/r"], undefined],
          ] as const) {
            yield* git(repo, ["remote", "set-url", "origin", url])
            assert.deepStrictEqual(yield* base.pushRepo(repo, null), expectedPush)
            if (expectGh === null) assert.strictEqual(yield* base.github(repo, null), null)
          }
        }),
        null,
        { sshConfig: config },
      )
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})

describe("a task's diff", () => {
  live("has every untracked file, whatever its name", function* () {
    const { task, wt } = yield* H.taskWithWork()
    const names = ["café.txt", "-n.txt", "plain.txt"]
    for (const name of names) yield* H.write(`${wt}/${name}`, `in ${name}\n`)
    const d = yield* diff(task.id)
    assert.deepStrictEqual([...(d.untracked ?? [])].toSorted(), ["-n.txt", "café.txt", "plain.txt"])
    for (const name of names) assert.include(d.patch, `+in ${name}\n`)
  })

  live("of a project on a folder of its repository, is that folder's, with paths from the top", function* () {
    const repo = yield* H.initRepo(yield* tempDir, { "root.txt": "root\n", "web/src/a.txt": "a\n" })
    const task = yield* H.makeTask(yield* H.projectOn(`${repo}/web`), "Do it", { use_worktree: false })
    yield* H.writeFiles(repo, { "root.txt": "root, changed\n", "web/src/a.txt": "a, changed\n", "web/src/new.txt": "new\n", "outside.txt": "outside\n" })
    const d = yield* diff(task.id)
    assert.deepStrictEqual([d.untracked, (yield* changedFiles(task.id)).toSorted()], [["web/src/new.txt"], ["web/src/a.txt", "web/src/new.txt"]])
    assert.notInclude(d.stat, "root.txt")
  })

  live("without its worktree, is its branch's", function* () {
    const { repo, task, branch } = yield* H.taskWithWork()
    yield* H.write(`${repo}/main-only`, "not the task's\n")
    yield* (yield* Worktrees).teardown(task.id, { force: false, deleteBranch: false })
    let d = yield* diff(task.id)
    assert.deepStrictEqual([d.available, d.branch, d.untracked], [true, branch, []])
    assert.include(d.patch, "+++ b/a")
    assert.notInclude(d.patch, "main-only")
    assert.include(d.commits, " a\n")
    yield* git(repo, ["branch", "-D", branch])
    d = yield* diff(task.id)
    assert.isFalse(d.available)
    assert.include(d.reason, "is gone")
  })

  live("of a project on a folder of its repository, is the whole worktree's, and its branch's once that's gone", function* () {
    const repo = yield* H.initRepo(yield* tempDir, { "web/src/a.txt": "a\n" })
    const task = yield* started(yield* H.projectOn(`${repo}/web`), "Do it", { use_worktree: true })
    const top = (yield* git(task.worktree_path ?? "", ["rev-parse", "--show-toplevel"])).trim()
    yield* H.commitAll(top, "both", { "web/src/a.txt": "a, changed\n", "docs/b.md": "b\n" })
    const both = ["docs/b.md", "web/src/a.txt"]
    assert.deepStrictEqual((yield* changedFiles(task.id)).toSorted(), both)
    yield* (yield* Worktrees).teardown(task.id, { force: false, deleteBranch: false })
    assert.deepStrictEqual((yield* changedFiles(task.id)).toSorted(), both)
  })

  live("of a worktree removed meanwhile, is its branch's", function* () {
    const { repo, task, wt, branch } = yield* H.taskWithWork()
    yield* git(repo, ["worktree", "remove", "--force", wt])
    const d = yield* diff(task.id)
    assert.deepStrictEqual([d.available, d.branch], [true, branch])
    assert.include(d.patch, "+++ b/a")
  })

  it.live("of a worktree removed while git reads it, is its branch's", () => {
    const moved = { from: "", to: "" }
    const onDiffRead = Effect.suspend(() => (moved.from === "" ? Effect.void : H.sh("mv", [moved.from, moved.to]))).pipe(Effect.provide(NodeServices.layer))
    return run(
      Effect.gen(function* () {
        const { task, wt, branch } = yield* H.taskWithWork()
        yield* H.write(`${wt}/draft`, "uncommitted\n")
        ;[moved.from, moved.to] = [wt, `${wt}.gone`]
        let d = yield* diff(task.id)
        assert.deepStrictEqual([d.available, d.branch], [true, branch])
        assert.include(d.patch, "+++ b/a")
        yield* H.sh("mv", [`${wt}.gone`, wt])
        d = yield* diff(task.id)
        assert.deepStrictEqual([d.branch, d.untracked], [undefined, ["draft"]])
      }),
      null,
      { onDiffRead },
    )
  })

  live("counts new files as work to merge, whatever git status is told to show", function* () {
    const repo = yield* H.initRepo(yield* tempDir)
    yield* git(repo, ["config", "status.showUntrackedFiles", "no"])
    const t = yield* started(yield* H.projectOn(repo), "Do it")
    assert.isFalse(yield* hasWork(t))
    yield* H.write(`${t.worktree_path}/notes`, "1")
    assert.isTrue(yield* hasWork(t))
    yield* H.commitAll(t.worktree_path ?? "", "notes")
    assert.isTrue(yield* hasWork(t))
    yield* H.noFfMerge(repo, t.branch ?? "")
    assert.isFalse(yield* hasWork(t))
  })

  live("counts the commits and uncommitted files to merge, and says when the worktree or branch is gone", function* () {
    const { repo, task, wt, branch } = yield* H.taskWithWork()
    assert.deepStrictEqual(yield* mergeWork(task.id), mw("ok", "ok", 1, 0))
    const fs = yield* FileSystem.FileSystem
    const indexFile = yield* git(wt, ["rev-parse", "--path-format=absolute", "--git-path", "index"])
    const before = yield* fs.readFile(indexFile).pipe(Effect.orDie)
    yield* H.sh("touch", ["-d", "1 minute", `${wt}/a`])
    assert.deepStrictEqual([yield* mergeWork(task.id), yield* fs.readFile(indexFile).pipe(Effect.orDie)], [mw("ok", "ok", 1, 0), before])
    yield* H.commitFile(wt, "b")
    yield* H.writeFiles(wt, { c: "draft", a: "changed" })
    assert.deepStrictEqual(yield* mergeWork(task.id), mw("ok", "ok", 2, 2))
    yield* git(wt, ["checkout", "-q", "--", "a"])
    yield* H.remove(`${wt}/c`)
    yield* H.noFfMerge(repo, branch)
    assert.deepStrictEqual(yield* mergeWork(task.id), mw("ok", "ok", 0, 0))
    yield* H.commitFile(wt, "d")
    yield* H.remove(wt)
    assert.deepStrictEqual(yield* mergeWork(task.id), mw("ok", "gone", 1, null))
    yield* H.gits(repo, "worktree prune", `branch -qD ${branch}`)
    assert.deepStrictEqual(yield* mergeWork(task.id), mw("gone", "gone", null, null))
  })
})

describe("where a branch starts", () => {
  live(
    "from the latest base",
    function* () {
      const base = yield* TaskBase
      const { repo, other, project } = yield* stackingRepo
      const push = (file: string) => Effect.andThen(H.commitFile(other, file), Effect.andThen(git(other, ["push", "-q", "origin", "HEAD"]), H.rev(other)))
      const task = (title: string, baseBranch: string | null) =>
        Effect.gen(function* () {
          const made = yield* H.makeTask(project, title)
          if (baseBranch !== null) yield* H.patchTask(made.id, { base_branch: baseBranch }).pipe(Effect.orDie)
          const t = yield* H.setUp(made.id)
          const wt = t.worktree_path ?? ""
          const tracks = (yield* (yield* Git).run(wt, ["rev-parse", "--abbrev-ref", "@{upstream}"])).ok
          assert.isFalse(yield* hasWork(t), title)
          const [d, head] = [yield* diff(t.id), yield* H.rev(wt)]
          assert.deepStrictEqual([d.merge_base, d.commits, d.patch], [head, "", ""], title)
          return { t, head, tracks, log: yield* log(t.id) }
        })
      const compared = (b: string) => base.compareRef(repo, b)

      let latest = yield* push("notes")
      yield* H.write(`${repo}/notes`, "mine")
      let r = yield* task("Dirty", null)
      assert.deepStrictEqual([r.head, yield* compared("master"), r.tracks], [latest, "origin/master", false])
      assert.include(r.log, "Branching from origin/master, 1 commit ahead of master, which couldn't be fast-forwarded")
      assert.include(r.log, "(from origin/master)")
      assert.notStrictEqual(yield* H.rev(repo, "master"), latest)

      yield* git(repo, ["checkout", "-q", "notes"])
      latest = yield* push("b")
      r = yield* task("Clean", null)
      assert.deepStrictEqual([r.head, yield* H.rev(repo, "master"), yield* compared("master")], [latest, latest, "master"])
      assert.include(r.log, "Pulled master from origin/master (2 new commits)")

      yield* git(repo, ["commit", "-q", "--allow-empty", "-m", "local"])
      const local = yield* H.rev(repo, "master")
      r = yield* task("Ahead", null)
      assert.deepStrictEqual([r.head, yield* compared("master")], [local, "master"])

      latest = yield* push("c")
      r = yield* task("Diverged", null)
      assert.deepStrictEqual([r.head, yield* compared("master"), yield* H.rev(repo, "master")], [latest, "origin/master", local])
      assert.include(r.log, "master has diverged from origin/master; branching from origin/master, without the 1 commit only master has")

      yield* H.gits(repo, "reset -q --hard origin/master", "branch -q --unset-upstream")
      latest = yield* push("d")
      r = yield* task("No upstream", null)
      assert.deepStrictEqual([r.head, yield* compared("master")], [latest, "master"])

      yield* git(other, ["push", "-q", "origin", "HEAD:dev"])
      r = yield* task("Remote only", "dev")
      assert.deepStrictEqual([r.head, yield* compared("dev")], [latest, "origin/dev"])
      assert.isTrue(!r.tracks && r.log.includes("(from origin/dev)"), r.log)
      yield* H.commitFile(r.t.worktree_path ?? "", "feature")
      const d = yield* diff(r.t.id)
      assert.deepStrictEqual([d.merge_base, (d.commits ?? "").split("\n").filter((l) => l !== "").length], [latest, 1])
      assert.include(d.patch, "+++ b/feature")

      yield* git(repo, ["remote", "set-url", "origin", `${repo}/../gone`])
      yield* push("e")
      r = yield* task("Offline", null)
      assert.strictEqual(r.head, latest, r.log)
      assert.include(r.log, "Could not fetch origin/master; branching from the copy fetched before")
    },
    30_000,
  )

  live("a task stacked on another starts from its branch and compares with it", function* () {
    const { repo, project } = yield* stackingRepo
    const a = yield* startCommit(project, "First", "a-file")
    let b = yield* H.makeTask(project, "Second", { start_from: "x-1" })
    assert.deepStrictEqual(b.start_from, { type: "task", task_id: a.t.id })
    b = yield* H.setUp(b.id)
    const bWt = b.worktree_path ?? ""
    assert.deepStrictEqual([yield* H.rev(bWt), b.base_branch, yield* hasWork(b)], [a.tip, a.branch, false])
    assert.include(yield* log(b.id), "Lands after X-1: starting from its branch")
    yield* H.commitFile(bWt, "b-file")
    assert.deepStrictEqual([yield* changedFiles(b.id), yield* hasWork(b)], [["b-file"], true])
    yield* Effect.flip(H.patchTask(b.id, { start_from: null }))

    const c = yield* H.makeTask(project, "Third")
    const d = yield* started(project, "Fourth", { start_from: `task:${c.id}` })
    const cNow = yield* H.getTask(c.id)
    assert.deepStrictEqual([cNow.worktree_state, d.base_branch], ["ready", cNow.branch])
    assert.include(yield* log(d.id), "Setting up X-3's worktree first")

    yield* git(repo, ["merge", "-q", "--ff-only", b.branch ?? ""])
    yield* done(b.id)
    assert.deepStrictEqual(yield* (yield* Worktrees).removeIfMerged(b.id, false), { _tag: "Removed", into: "master" })
    yield* done(a.t.id)
    const e = yield* started(project, "Fifth", { start_from: "X-1" })
    assert.deepStrictEqual([e.base_branch, yield* H.rev(e.worktree_path ?? "")], ["master", yield* H.rev(repo, "master")])
    assert.include(yield* log(e.id), "X-1 is merged already, so starting from master")
  })

  live("a stacked task keeps its base when its setup script fails", function* () {
    const { project } = yield* stackingRepo
    const a = yield* started(project, "First")
    let b = yield* H.makeTask(project, "Second", { start_from: "X-1" })
    yield* H.updateProject(project.id, { setup_script: "exit 1" })
    assert.include(yield* H.failure(H.setUp(b.id)), "script exited with exit status: 1")
    const failed = yield* H.getTask(b.id)
    H.eq([failed.worktree_state, failed.base_branch, yield* H.failure(H.patchTask(b.id, { start_from: "master" }))], ["error", a.branch, "worktree_made"])
    yield* H.updateProject(project.id, { setup_script: "" })
    b = yield* H.setUp(b.id)
    assert.strictEqual(b.base_branch, a.branch)
  })

  live("a stacked task merges where the task it stacks on went", function* () {
    const base = yield* TaskBase
    const { repo, project } = yield* stackingRepo
    const a = yield* startCommit(project, "First", "parent-file")
    const b = yield* startCommit(project, "Second", "child-file", { start_from: "X-1" })
    yield* squashDone(repo, a.t, "First")
    H.eq(
      [yield* base.taskBase(yield* H.getTask(b.t.id), project), yield* changedFiles(b.t.id), (yield* diff(b.t.id)).base],
      ["master", ["child-file"], "master"],
    )
    yield* git(b.wt, ["rebase", "-q", "--onto", "master", a.branch])
    H.eq([yield* changedFiles(b.t.id), (yield* diff(b.t.id)).merge_base], [["child-file"], yield* H.rev(repo, "master")])
    yield* H.gits(repo, `worktree remove --force ${a.wt}`, `branch -q -D ${a.branch}`)
    assert.deepStrictEqual(yield* changedFiles(b.t.id), ["child-file"])
  })

  liveEach("a task started from a merged task goes where that went", [false, true], function* (afterFirst) {
    const base = yield* TaskBase
    const { repo, project } = yield* stackingRepo
    const a = yield* startCommit(project, "First", "parent-file")
    const b = yield* startCommit(project, "Second", "child-file", { start_from: "X-1" })
    yield* squashDone(a.wt, b.t, "Second")
    const firstMerged = Effect.andThen(squashDone(repo, a.t, "First"), teardownBranch(a.t.id))
    if (afterFirst) yield* firstMerged
    const c = yield* started(project, "Third", { start_from: "X-2" })
    const went = afterFirst ? "master" : a.branch
    assert.deepStrictEqual([c.base_branch, yield* H.rev(c.worktree_path ?? "")], [went, yield* H.rev(repo, went)], String(afterFirst))
    assert.include(yield* log(c.id), `X-2 is merged already, so starting from ${went}`)
    yield* H.commitFile(c.worktree_path ?? "", "third-file")
    if (!afterFirst) yield* firstMerged
    assert.deepStrictEqual([yield* base.taskBase(yield* H.getTask(c.id), project), yield* changedFiles(c.id)], ["master", ["third-file"]], String(afterFirst))
  })

  liveEach(
    "a stacked task keeps its own changes when the branch it stacks on is deleted",
    ["done", "teardown"] as const,
    function* (how) {
      const [base, g] = [yield* TaskBase, yield* Git]
      const { repo, project } = yield* stackingRepo
      const a = yield* startCommit(project, "First", "parent-file")
      const b = yield* started(project, "Second", { start_from: "X-1" })
      const bWt = b.worktree_path ?? ""
      const takenIn = yield* H.commitFile(a.wt, "more-parent-file")
      yield* git(bWt, ["merge", "-q", "--no-edit", a.branch])
      yield* H.commitFile(bWt, "child-file")
      yield* H.commitFile(a.wt, "latest-parent-file")
      yield* H.squashMerge(repo, a.branch, "First")
      yield* H.gits(repo, `push -q origin master ${a.branch}:${a.branch}`, "fetch -q origin")
      yield* H.setColumns(b.id, { running: true })
      yield* done(a.t.id)
      if (how === "done") {
        yield* (yield* Reactor).idle
        assert.strictEqual(yield* g.commit(repo, startRef(b.id)), takenIn, how)
        yield* H.gits(repo, `worktree remove --force ${a.wt}`, `branch -q -D ${a.branch}`)
      } else yield* teardownBranch(a.t.id)
      assert.strictEqual(yield* g.commit(repo, `refs/heads/${a.branch}`), null)
      yield* H.gits(repo, `push -q origin --delete ${a.branch}`, "fetch -q --prune origin")
      const bNow = yield* H.getTask(b.id)
      H.eq(
        [yield* changedFiles(b.id), (yield* base.changesBase(bWt, bNow, project)).start, yield* base.workScope(bWt, bNow, project)],
        [["child-file"], yield* H.rev(bWt, "HEAD~1"), { ref: takenIn, ownStart: true }],
        how,
      )
      yield* H.setColumns(b.id, { running: false })
      yield* (yield* Reactor).idle
      yield* (yield* Worktrees).teardown(b.id, { force: false, deleteBranch: false })
      H.eq(yield* changedFiles(b.id), ["child-file"], how)
      yield* H.setUp(b.id)
      yield* git(bWt, ["rebase", "-q", "--onto", "master", "HEAD~1"])
      const master = yield* H.rev(repo, "master")
      H.eq(
        [yield* changedFiles(b.id), (yield* diff(b.id)).merge_base, yield* base.workScope(bWt, yield* H.getTask(b.id), project)],
        [["child-file"], master, { ref: master, ownStart: false }],
        how,
      )
      yield* (yield* TaskDeletion).delete(b.id, { deleteBranch: false }, Actor.user)
      assert.strictEqual(yield* g.commit(repo, startRef(b.id)), null)
    },
    30_000,
  )

  live("a remote's branch is that remote's", function* () {
    const base = yield* TaskBase
    const { root, repo, other, project } = yield* stackingRepo
    const fork = `${root}/fork`
    yield* git(root, ["clone", "-q", "--bare", `${root}/origin`, fork])
    yield* git(repo, ["remote", "add", "upstream", fork])
    const theirs = yield* pushBranch(other, fork, "feature", "fork-file")
    yield* git(other, ["reset", "-q", "--hard", "origin/master"])
    const ours = yield* H.commitFile(other, "origin-file")
    yield* git(other, ["push", "-q", "origin", "feature"])
    let t = yield* started(project, "Fork's", { start_from: "upstream/feature" })
    const wt = t.worktree_path ?? ""
    assert.deepStrictEqual([yield* H.rev(wt), t.base_branch], [theirs, "master"])
    assert.include(yield* log(t.id), "upstream/feature is on upstream, which this task's pull request doesn't go to")
    yield* H.commitFile(wt, "mine")
    t = yield* H.getTask(t.id)
    H.eq([yield* changedFiles(t.id), yield* hasWork(t), yield* base.workScope(wt, t, project)], [["mine"], true, { ref: theirs, ownStart: true }])
    t = yield* started(project, "Origin's", { start_from: "origin/feature" })
    assert.deepStrictEqual([yield* H.rev(t.worktree_path ?? ""), t.base_branch], [ours, "feature"])
  })

  live("a task can start from a commit or a remote branch", function* () {
    const { repo, other, project } = yield* stackingRepo
    const first = yield* H.rev(repo, "master")
    yield* H.commitFile(repo, "later")
    let t = yield* H.makeTask(project, "Old", { start_from: first.slice(0, 8) })
    assert.deepStrictEqual(t.start_from, { type: "commit", commit: first.slice(0, 8) })
    t = yield* H.setUp(t.id)
    assert.deepStrictEqual([yield* H.rev(t.worktree_path ?? ""), t.base_branch], [first, "master"])
    assert.include(yield* log(t.id), `Starting from commit ${first.slice(0, 12)}`)

    yield* git(repo, ["checkout", "-q", "-b", "side", first])
    const side = yield* H.commitFile(repo, "side-file")
    yield* git(repo, ["checkout", "-q", "master"])
    t = (yield* startCommit(project, "Side", "mine", { start_from: `commit:${side}` })).t
    assert.deepStrictEqual([yield* changedFiles(t.id), (yield* diff(t.id)).merge_base], [["mine"], side])

    const elsewhere = yield* pushBranch(other, "origin", "elsewhere", "elsewhere-file")
    yield* H.gits(other, "push -q origin --delete elsewhere", "push -q origin elsewhere:refs/keep/elsewhere")
    t = yield* started(project, "Fetched", { start_from: elsewhere })
    assert.strictEqual(yield* H.rev(t.worktree_path ?? ""), elsewhere)

    t = yield* H.makeTask(project, "Nowhere", { start_from: "deadbeefdeadbeef" })
    assert.include(yield* H.failure(H.setUp(t.id)), "commit deadbeefdeadbeef isn't in the repository (give its full SHA to fetch it)")
    assert.strictEqual((yield* H.getTask(t.id)).worktree_state, "error")
    t = yield* H.patchTask(t.id, { start_from: first.slice(0, 8) }).pipe(Effect.orDie)
    assert.deepStrictEqual([t.worktree_state, t.worktree_error, yield* H.rev((yield* H.setUp(t.id)).worktree_path ?? "")], ["none", null, first])

    const feature = yield* pushBranch(other, "origin", "feature", "feature-file", { from: "origin/master" })
    yield* git(repo, ["fetch", "-q", "origin"])
    t = yield* started(project, "Feature", { start_from: "origin/feature" })
    assert.deepStrictEqual([yield* H.rev(t.worktree_path ?? ""), t.base_branch], [feature, "feature"])
  })
})

const pr = (state: PullRequestView["state"], head: string, oid: string, cross: boolean): PullRequestView => ({
  state,
  headRefName: head,
  baseRefName: "master",
  headRefOid: oid,
  isCrossRepository: cross,
  url: "https://github.com/o/r/pull/0",
})

const prTest = (
  name: string,
  repoName: string,
  f: (asked: Ref.Ref<ReadonlyArray<string>>, prs: Ref.Ref<Record<string, PullRequestView>>) => Generator<H.BoardEff, void, never>,
) =>
  it.live(name, () =>
    Effect.gen(function* () {
      const [asked, prs] = [yield* Ref.make<ReadonlyArray<string>>([]), yield* Ref.make<Record<string, PullRequestView>>({})]
      const github: GitHubAccessShape = {
        ...noGitHubStacks(),
        fetchEnv: () => Effect.succeed({}),
        pullRequest: (_cwd, _account, ref, inRepo) =>
          Effect.gen(function* () {
            yield* Ref.update(asked, (all) => [...all, `pr view ${ref} --repo ${inRepo}`])
            const found = inRepo === repoName ? (yield* Ref.get(prs))[ref] : undefined
            return found === undefined ? yield* new GitHubUnavailable({ reason: "no such pull request" }) : found
          }),
      }
      yield* run(
        Effect.gen(() => f(asked, prs)),
        github,
      )
    }).pipe(Effect.scoped),
  )

describe("a task started from a pull request", () => {
  prTest("starts from its branch, its head commit, or where it went", "o/r", function* (asked, prs) {
    const { repo, other, project } = yield* stackingRepo
    yield* git(repo, ["remote", "set-url", "--push", "origin", "git@github.com:o/r.git"])
    const feature = yield* pushBranch(other, "origin", "feature", "feature-file")
    const fork = yield* pushBranch(other, "origin", "fork", "fork-file", { from: "master", refspec: "fork:refs/pull/8/head" })
    yield* Ref.set(prs, { "7": pr("OPEN", "feature", feature, false), "8": pr("OPEN", "patch-1", fork, true), "9": pr("MERGED", "done", feature, false) })

    let t = yield* H.makeTask(project, "On a PR", { start_from: "#7" })
    assert.deepStrictEqual(t.start_from, { type: "pull_request", number: 7 })
    t = yield* H.setUp(t.id)
    assert.deepStrictEqual([yield* H.rev(t.worktree_path ?? ""), t.base_branch], [feature, "feature"])
    assert.include(yield* Ref.get(asked), "pr view 7 --repo o/r")
    yield* H.commitFile(t.worktree_path ?? "", "mine")
    assert.deepStrictEqual(yield* changedFiles(t.id), ["mine"])

    t = yield* started(project, "On a fork's PR", { start_from: "https://github.com/o/r/pull/8/files" })
    assert.deepStrictEqual([yield* H.rev(t.worktree_path ?? ""), t.base_branch], [fork, "master"])
    assert.include(yield* log(t.id), "Pull request #8 is from a fork")
    assert.strictEqual((yield* started(project, "On a merged PR", { start_from: "pr:9" })).base_branch, "master")
    assert.include(
      yield* H.failure(started(project, "Elsewhere", { start_from: "https://github.com/o/other/pull/7" })),
      "pull request #7 is in o/other, not in the project's repository o/r",
    )
    assert.include(yield* H.failure(started(project, "Missing", { start_from: "#10" })), "couldn't read pull request #10 of o/r with gh")
  })

  prTest("is looked up where the project's tasks open theirs", "o/upstream", function* (asked, prs) {
    const base = yield* TaskBase
    const { root, repo, other, project } = yield* stackingRepo
    const up = yield* addUpstream(root, repo)
    const feature = yield* pushBranch(other, up, "feature", "feature-file")
    yield* Ref.set(prs, { "7": pr("OPEN", "feature", feature, false) })
    for (const from of ["https://github.com/o/upstream/pull/7", "#7"]) {
      const t = yield* started(project, "On upstream's PR", { start_from: from })
      H.eq(
        [yield* H.rev(t.worktree_path ?? ""), t.base_branch, yield* base.github(repo, t.base_branch)],
        [feature, "master", { remote: "upstream", repo: "o/upstream" }],
        from,
      )
      assert.include(yield* log(t.id), "Pull request #7 has its branch on upstream")
    }
    assert.isTrue((yield* Ref.get(asked)).every((l) => l.endsWith("--repo o/upstream")))
    yield* H.gits(repo, "fetch -q upstream", "branch -q --track feature upstream/feature")
    const t = yield* started(project, "On upstream's branch", { start_from: "#7" })
    assert.deepStrictEqual([t.base_branch, yield* base.github(repo, t.base_branch)], ["feature", { remote: "upstream", repo: "o/upstream" }])
  })
})

describe("stacks", () => {
  live("a stacked task still goes where its merged parent went once that is deleted", function* () {
    const base = yield* TaskBase
    const { repo, project } = yield* stackingRepo
    const a = yield* startCommit(project, "First", "parent-file")
    const b = yield* startCommit(project, "Second", "child-file", { start_from: "X-1" })
    const c = yield* H.makeTask(project, "Third", { start_from: "X-1" })
    yield* squashDone(repo, a.t, "First")
    yield* (yield* Restack).settled(b.t.id)
    yield* teardownBranch(a.t.id)
    yield* (yield* TaskDeletion).delete(a.t.id, { deleteBranch: false }, Actor.user)
    const [bNow, cNow, master] = [yield* H.getTask(b.t.id), yield* H.getTask(c.id), yield* H.rev(repo, "master")]
    assert.deepStrictEqual([bNow.base_branch, bNow.start_from], ["master", { type: "commit", commit: master }])
    assert.notStrictEqual(a.tip, master)
    assert.deepStrictEqual([yield* base.taskBase(bNow, project), yield* changedFiles(b.t.id)], ["master", ["child-file"]])
    assert.include(yield* log(b.t.id), "X-1, which this task landed after, was deleted: it's merged, so this task goes to master")
    assert.deepStrictEqual([cNow.base_branch, cNow.start_from, yield* H.rev((yield* H.setUp(c.id)).worktree_path ?? "")], ["master", null, master])
  })

  live("deleting a merged middle task stacks its tasks on the one below", function* () {
    const base = yield* TaskBase
    const { repo, project } = yield* stackingRepo
    const a = yield* startCommit(project, "First", "first-file")
    const b = yield* startCommit(project, "Second", "second-file", { start_from: "X-1" })
    const c = yield* startCommit(project, "Third", "third-file", { start_from: "X-2" })
    const d = yield* H.makeTask(project, "Fourth", { start_from: "X-2" })
    yield* squashDone(a.wt, b.t, "Second")
    yield* (yield* TaskDeletion).delete(b.t.id, { deleteBranch: true }, Actor.user)
    const onFirst = { type: "task", task_id: a.t.id }
    let [cNow, dNow] = [yield* H.getTask(c.t.id), yield* H.getTask(d.id)]
    assert.deepStrictEqual(
      [cNow.start_from, cNow.base_branch, dNow.start_from, dNow.base_branch, yield* changedFiles(c.t.id)],
      [onFirst, a.branch, onFirst, null, ["third-file"]],
    )
    assert.include(yield* log(c.t.id), "X-2, which this task landed after, was deleted: it's merged into X-1, so this task lands after that now")
    yield* squashDone(repo, a.t, "First")
    yield* teardownBranch(a.t.id)
    ;[cNow, dNow] = [yield* H.getTask(c.t.id), yield* H.getTask(d.id)]
    assert.deepStrictEqual(
      [yield* base.taskBase(cNow, project), yield* base.taskBase(dNow, project), yield* changedFiles(c.t.id), (yield* diff(c.t.id)).base],
      ["master", "master", ["third-file"], "master"],
    )
    dNow = yield* H.setUp(d.id)
    assert.deepStrictEqual([yield* H.rev(dNow.worktree_path ?? ""), dNow.base_branch], [yield* H.rev(repo, "master"), "master"])
  })

  live("a task stacked on an unpushed branch opens its pull request where that one's goes", function* () {
    const base = yield* TaskBase
    const { root, repo, project } = yield* stackingRepo
    yield* addUpstream(root, repo)
    const a = yield* H.makeTask(project, "First")
    const b = yield* started(project, "Second", { start_from: "X-1" })
    const aNow = yield* H.getTask(a.id)
    assert.strictEqual(b.base_branch, aNow.branch)
    const goesTo = (t: Task) => Effect.flatMap(base.remoteBase(t, project), (b2) => base.github(repo, b2))
    const up = { remote: "upstream", repo: "o/upstream" }
    assert.deepStrictEqual([yield* goesTo(aNow), yield* goesTo(b)], [up, up])
    yield* git(repo, ["config", `branch.${aNow.branch}.remote`, "origin"])
    assert.deepStrictEqual(yield* goesTo(b), { remote: "origin", repo: "o/origin" })
  })
})

describe("accounts", () => {
  it.live("worktree fetches use the project's account before the profile's", () =>
    Effect.gen(function* () {
      const asked = yield* Ref.make<ReadonlyArray<string>>([])
      const github: GitHubAccessShape = {
        ...noGitHubStacks(),
        fetchEnv: (_cwd, account) =>
          Effect.as(
            Ref.update(asked, (all) => [...all, `${account}`]),
            {
              GIT_CONFIG_COUNT: "1",
              GIT_CONFIG_KEY_0: "url./nonexistent/.insteadOf",
              GIT_CONFIG_VALUE_0: "https://github.com/",
            },
          ),
        pullRequest: () => Effect.succeed(null),
      }
      yield* run(
        Effect.gen(function* () {
          const { repo, project, task } = yield* H.taskWithWork()
          yield* H.gits(
            repo,
            "remote add origin https://github.com/o/r.git",
            "update-ref refs/remotes/origin/master master",
            "branch --set-upstream-to=origin/master master",
          )
          yield* (yield* Profiles).update(task.profile_id, { github_account: "profile-login" }).pipe(Effect.orDie)
          yield* H.updateProject(project.id, { github_account: "project-login" })
          const one = yield* started(project, "Project account")
          yield* H.updateProject(project.id, { github_account: null })
          const two = yield* started(project, "Profile account")
          assert.deepStrictEqual(yield* Ref.get(asked), ["project-login", "profile-login"])
          for (const t of [one, two]) {
            assert.include(yield* log(t.id), "Could not fetch origin/master; branching from the copy fetched before")
            assert.strictEqual(yield* H.rev(t.worktree_path ?? ""), yield* H.rev(repo, "master"))
          }
        }),
        github,
      )
    }).pipe(Effect.scoped),
  )
})
