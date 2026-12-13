import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import type { Task, TaskId } from "@huntaway/contracts"
import { fakeGitHub, git, tempDir, TestBoard } from "@huntaway/testing"
import type { FakeGitHub } from "@huntaway/testing"
import { Worktrees } from "../git/Worktrees.ts"
import { Actor } from "../platform/Changes.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { Fanout, FanoutStopWait } from "./Fanout.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const ME = { host: "github.com", login: "me", token: "tok-me", active: true }
type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)

const fsDo = <A, E>(f: (fs: FileSystem.FileSystem) => Effect.Effect<A, E>) => Effect.flatMap(FileSystem.FileSystem, (fs) => f(fs).pipe(Effect.orDie))
const exists = (p: string) => fsDo((fs) => fs.exists(p))
const write = (p: string, text: string) => fsDo((fs) => fs.writeFileString(p, text))
const commit = (dir: string, msg: string) =>
  git(dir, ["add", "."]).pipe(Effect.andThen(git(dir, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", msg])))
const hasRef = (dir: string, ref: string) =>
  Effect.exit(git(dir, ["rev-parse", "--verify", "--quiet", ref])).pipe(Effect.map((e) => e._tag === "Success" && e.value !== ""))
const reload = (id: TaskId) => Effect.flatMap(TaskRepo, (r) => r.get(id)).pipe(Effect.map((t) => t ?? null))
const notices = (id: TaskId) =>
  Effect.flatMap(Threads, (t) => t.stored(id)).pipe(
    Effect.orDie,
    Effect.map((s) => s.entries.flatMap((e) => (e.item.type === "notice" ? [e.item.text] : []))),
  )
const pick = (id: TaskId, opts: Parameters<Fanout["Service"]["pick"]>[1] = {}) =>
  Effect.flatMap(Fanout, (f) => f.pick(id, opts)).pipe(Effect.map((r) => r.results))
const facts = (id: TaskId) => Effect.flatMap(Fanout, (f) => f.facts(id))
const at = <T>(xs: ReadonlyArray<T>, i: number): T => xs[i] ?? assert.fail(`no element ${i}`)
const pushOrigin = (t: Task) => git(t.worktree_path ?? "", ["push", "-q", "-u", "origin", t.branch ?? ""])

const test = (name: string, f: (fake: FakeGitHub) => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.live(name, () =>
    Effect.flatMap(fakeGitHub({ accounts: [ME] }), (fake) =>
      Effect.gen(() => f(fake)).pipe(
        Effect.provide(Layer.merge(TestBoard({ ghBin: fake.bin }), Layer.succeed(FanoutStopWait, { for: "300 millis", every: "20 millis" }))),
      ),
    ).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

const fannedOut = Effect.gen(function* () {
  const root = yield* tempDir
  const [repo, origin] = [`${root}/repo`, `${root}/origin.git`]
  yield* fsDo((fs) => fs.makeDirectory(repo, { recursive: true }))
  yield* git(root, ["init", "-q", "--bare", "-b", "master", origin])
  yield* git(repo, ["init", "-q", "-b", "master"])
  yield* write(`${repo}/readme`, "hi\n")
  yield* commit(repo, "init")
  yield* git(repo, ["remote", "add", "origin", origin])
  yield* git(repo, ["push", "-q", "-u", "origin", "master"])
  const profile = yield* (yield* Profiles).create({ name: "p" }).pipe(Effect.orDie)
  const project = yield* (yield* Projects).create({ profile_id: profile.id, name: "x", repo_path: repo, key: "X", base_branch: "master" }).pipe(Effect.orDie)
  const tasks: Array<Task> = []
  for (const model of ["opus", "sonnet", "haiku"]) {
    const t = yield* (yield* Tasks).create({ project_id: project.id, title: "Do it", model, fanout_id: "f-1" }, Actor.user).pipe(Effect.orDie)
    const ready = yield* (yield* Worktrees).setup(t.id).pipe(Effect.orDie)
    const wt = ready.worktree_path ?? ""
    yield* write(`${wt}/${model}`, `${model}\n`)
    yield* commit(wt, model)
    tasks.push(ready)
  }
  return { root, repo, origin, profile, tasks, a: at(tasks, 0), b: at(tasks, 1), c: at(tasks, 2) }
})

describe("Fanout", () => {
  test("lists how long each ran and what is uncommitted", function* () {
    const { tasks, a, b, c } = yield* fannedOut
    const wt = b.worktree_path ?? ""
    yield* write(`${wt}/loose`, "x")
    yield* git(wt, ["push", "-q", "-u", "origin", b.branch ?? ""])
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT INTO runs (id, task_id, kind, status, created_at, ended_at) VALUES
      ('r1', ${a.id}, 'prompt', 'exited', '2026-01-01T10:00:00.000Z', '2026-01-01T10:01:30.000Z'),
      ('r2', ${a.id}, 'prompt', 'exited', '2026-01-01T11:00:00.000Z', '2026-01-01T11:00:30.000Z')`
    const got = yield* facts(c.id)
    const [g0, g1] = [at(got, 0), at(got, 1)]
    eq(
      got.map((f) => f.id),
      tasks.map((t) => t.id),
    )
    eq([Math.round(g0.run_secs), g0.runs, g0.uncommitted, g0.pushed, g0.branch], [120, 2, [], null, a.branch])
    eq([g1.uncommitted, g1.uncommitted_count, g1.pushed], [["?? loose"], 1, `origin/${b.branch}`])
  })

  test("picking one completes the others and keeps uncommitted work", function* () {
    const { repo, a, b, c } = yield* fannedOut
    const cWt = c.worktree_path ?? ""
    yield* write(`${cWt}/draft`, "not committed")
    let r = yield* pick(a.id)
    eq([r.length, at(r, 0).key, at(r, 0).completed, at(r, 0).worktree, at(r, 0).branch, at(r, 0).pr], [2, "X-2", true, "removed", "kept", "none"])
    eq([at(r, 1).completed, at(r, 1).worktree], [true, "kept"])
    assert.include(at(r, 1).notes[0] ?? "", "uncommitted")
    for (const t of [b, c]) {
      const now = yield* reload(t.id)
      eq([now?.status, now?.resolution], ["done", "not_done"])
    }
    eq(
      [(yield* reload(a.id))?.status, yield* exists(a.worktree_path ?? ""), yield* exists(b.worktree_path ?? ""), yield* exists(`${cWt}/draft`)],
      [a.status, true, false, true],
    )
    assert.isTrue(yield* hasRef(repo, `refs/heads/${b.branch}`))
    assert.isTrue((yield* notices(b.id)).some((n) => n.includes("X-1, made from the same prompt, was picked")))
    eq([(yield* Effect.flip(pick(b.id)))._tag, (yield* reload(a.id))?.status], ["Conflict", a.status])
    r = yield* pick(a.id, { delete_branches: true, discard_uncommitted: true })
    eq([at(r, 0).completed, at(r, 0).worktree, at(r, 0).branch], [false, "none", "deleted"])
    eq([at(r, 1).worktree, at(r, 1).branch, at(r, 1).notes, yield* exists(cWt)], ["removed", "deleted", [], false])
    for (const t of [b, c]) eq([yield* hasRef(repo, `refs/heads/${t.branch}`), (yield* reload(t.id))?.branch], [false, null])
    assert.isTrue(yield* hasRef(repo, `refs/heads/${a.branch}`))
  })

  test("deletes pushed branches and closes pull requests only when asked, as the task's account", function* (fake) {
    const { repo, origin, profile, a, b, c } = yield* fannedOut
    yield* (yield* Profiles).update(profile.id, { github_account: "me" })
    for (const t of [b, c]) yield* pushOrigin(t)
    const pr = "https://github.com/o/r/pull/7"
    yield* (yield* Tasks).change(b.id, () => ({ pr_url: pr }), Actor.board)
    const closes = Effect.map(fake.calls, (cs) => cs.filter((x) => x.args[0] === "pr" && x.args[1] === "close"))
    let r = yield* pick(a.id, { delete_branches: true })
    const b1 = `refs/heads/${b.branch}`
    eq([at(r, 0).branch, at(r, 0).pushed_branch, at(r, 0).pr, at(r, 1).branch, at(r, 1).pushed_branch], ["kept", "kept", "kept", "deleted", "deleted"])
    assert.include(at(r, 0).notes[0] ?? "", "its pull request is still open")
    eq([yield* hasRef(origin, b1), yield* hasRef(repo, b1), yield* hasRef(origin, `refs/heads/${c.branch}`), yield* closes], [true, true, false, []])
    is(at(yield* facts(a.id), 1).pushed, `origin/${b.branch}`)

    yield* fake.update((s) => ({ ...s, routes: { [`pr close ${pr}`]: { stdout: "" } } }))
    r = yield* pick(a.id, { close_prs: true, delete_branches: true })
    const cache = `${(yield* ServerConfig).cacheDir}/huntaway/gh-account`
    eq([at(r, 0).pr, at(r, 0).branch, at(r, 0).pushed_branch, at(r, 0).notes], ["closed", "deleted", "deleted", []])
    eq(
      (yield* closes).map((x) => [x.args.join(" "), x.as]),
      [[`pr close ${pr}`, "me"]],
    )
    eq(
      [yield* hasRef(origin, b1), yield* hasRef(repo, b1), yield* hasRef(repo, `refs/heads/${a.branch}`), yield* fsDo((fs) => fs.readDirectory(cache))],
      [false, false, true, []],
    )
  })

  test("deletes a pushed branch that couldn't be deleted by picking again", function* () {
    const { repo, origin, a, b } = yield* fannedOut
    yield* pushOrigin(b)
    const hook = `${origin}/hooks/pre-receive`
    yield* write(hook, "#!/bin/sh\necho no deleting >&2\nexit 1\n")
    yield* fsDo((fs) => fs.chmod(hook, 0o755))
    const b1 = `refs/heads/${b.branch}`
    let r = at(yield* pick(a.id, { delete_branches: true }), 0)
    eq([r.worktree, r.branch, r.pushed_branch, yield* hasRef(repo, b1), yield* hasRef(origin, b1)], ["removed", "kept", "kept", true, true])
    assert.include(r.notes[0] ?? "", "no deleting")
    yield* fsDo((fs) => fs.remove(hook))
    r = at(yield* pick(a.id, { delete_branches: true }), 0)
    eq([r.branch, r.pushed_branch, r.notes, yield* hasRef(repo, b1), yield* hasRef(origin, b1)], ["deleted", "deleted", [], false, false])
  })

  test("doesn't delete the branch a task's branch tracks under another name", function* () {
    const { repo, origin, a, b } = yield* fannedOut
    yield* git(b.worktree_path ?? "", ["push", "-q", "-u", "origin", "HEAD:refs/heads/release"])
    yield* pick(a.id, { delete_branches: true })
    assert.isTrue(yield* hasRef(origin, "refs/heads/release"), "the branch it tracked was deleted")
    assert.isFalse(yield* hasRef(repo, `refs/heads/${b.branch}`), "its own branch is still deleted")
  })

  test("keeps a worktree with commits on no branch", function* () {
    const { a, b } = yield* fannedOut
    const wt = b.worktree_path ?? ""
    yield* git(wt, ["checkout", "-q", "--detach"])
    yield* write(`${wt}/loose`, "x")
    yield* commit(wt, "detached")
    const f = yield* facts(a.id)
    const r = yield* pick(a.id, { delete_branches: true, discard_uncommitted: true, close_prs: true })
    eq([at(f, 1).stray_commits, at(f, 1).uncommitted_count, at(f, 2).stray_commits, yield* exists(`${wt}/loose`)], [1, 0, 0, true])
    eq([at(r, 0).completed, at(r, 0).worktree, at(r, 0).branch, at(r, 1).worktree, at(r, 1).branch], [true, "kept", "kept", "removed", "deleted"])
    assert.include(at(r, 0).notes[0] ?? "", "1 commit on no branch")
  })

  test("leaves one whose agent doesn't stop as it is", function* () {
    const { a, b } = yield* fannedOut
    yield* (yield* Tasks).change(b.id, () => ({ running: true }), Actor.board)
    const r = yield* pick(a.id, { delete_branches: true, discard_uncommitted: true, close_prs: true })
    eq(
      [at(r, 0).completed, at(r, 0).worktree, at(r, 0).branch, (yield* reload(b.id))?.status, yield* exists(b.worktree_path ?? "")],
      [false, "kept", "kept", b.status, true],
    )
    eq([at(r, 1).completed, at(r, 1).worktree], [true, "removed"])
    assert.include(at(r, 0).notes[0] ?? "", "didn't stop in time")
  })

  test("picks over the profile's own tasks only", function* () {
    const { root, a } = yield* fannedOut
    const other = yield* (yield* Profiles).create({ name: "q" })
    const p = yield* (yield* Projects).create({ profile_id: other.id, name: "y", repo_path: `${root}/other`, key: "Y", use_worktrees: false })
    const tasks = yield* Tasks
    const theirs = yield* tasks.create({ project_id: p.id, title: "Theirs", fanout_id: "f-1" }, Actor.user)
    const alone = yield* tasks.create({ project_id: p.id, title: "Alone" }, Actor.user)
    eq([(yield* facts(a.id)).length, (yield* pick(a.id)).length, (yield* reload(theirs.id))?.status], [3, 2, theirs.status])
    eq([(yield* Effect.flip(pick(theirs.id)))._tag, (yield* Effect.flip(facts(alone.id)))._tag], ["FanoutRefused", "FanoutRefused"])
  })
})
