import { NodeServices } from "@effect/platform-node"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { fakeGitHub, fakePull, git, tempDir, TestBoard } from "@huntaway/testing"
import type { FakeGitHub, FakePull } from "@huntaway/testing"
import { Checkpoints } from "../git/Checkpoints.ts"
import { Restack } from "../git/Restack.ts"
import { startRef } from "../git/TaskBase.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { MergeTargets } from "../merge/MergeTargets.ts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { Runs } from "../runs/Runs.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { GhStacks } from "./GhStacks.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const ME = { host: "github.com", login: "me", token: "tok-me", active: true }
const onBoard = <A, E>(body: (fake: FakeGitHub) => Effect.Effect<A, E, BoardEnv>) =>
  Effect.gen(function* () {
    const fake = yield* fakeGitHub({ accounts: [ME] })
    return yield* body(fake).pipe(Effect.scoped, Effect.provide(TestBoard({ ghBin: fake.bin })))
  }).pipe(Effect.provide(NodeServices.layer))
const test = <A, E>(name: string, body: (fake: FakeGitHub) => Effect.Effect<A, E, BoardEnv>) => it.effect(name, () => onBoard(body))

const project = Effect.gen(function* () {
  const top = yield* tempDir
  const [repo, remote] = [`${top}/repo`, `${top}/remote.git`]
  yield* (yield* FileSystem.FileSystem).makeDirectory(repo, { recursive: true }).pipe(Effect.orDie)
  for (const [dir, cmd] of [
    [repo, "init -q -b master"],
    [repo, "commit -q --allow-empty -m init"],
    [top, `init -q --bare -b master ${remote}`],
    [repo, `remote add origin ${remote}`],
    [repo, "push -q -u origin master"],
  ] as const)
    yield* git(dir, cmd.split(" "))
  const profile = (yield* (yield* Profiles).create({ name: "p" }).pipe(Effect.orDie)).id
  const p = yield* (yield* Projects).create({ profile_id: profile, name: "x", key: "X", repo_path: repo, base_branch: "master" }).pipe(Effect.orDie)
  return { p, repo, remote }
})

const write = (dir: string, file: string, text: string) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) => fs.writeFileString(`${dir}/${file}`, text)).pipe(Effect.orDie)
const level = (p: Project, title: string, on: Task | null) =>
  Effect.gen(function* () {
    const made = yield* (yield* Tasks).create({ project_id: p.id, title, ...(on === null ? {} : { start_from: on.key }) }, Actor.user).pipe(Effect.orDie)
    const t = yield* (yield* Worktrees).setup(made.id).pipe(Effect.orDie)
    const wt = t.worktree_path ?? ""
    yield* write(wt, `${title.toLowerCase()}.txt`, `${title}\n`)
    yield* git(wt, ["add", "."])
    yield* git(wt, ["commit", "-q", "-m", title])
    yield* git(wt, ["push", "-q", "-u", "origin", t.branch ?? ""])
    return yield* reload(t.id)
  })
const url = (n: number) => `https://github.com/o/r/pull/${n}`
const pullOf = (n: number, t: Task, base: string, more: Partial<FakePull> = {}) => fakePull({ number: n, head: t.branch ?? "", base, ...more })
const setPulls = (fake: FakeGitHub, pulls: ReadonlyArray<FakePull>, stacks: Readonly<Record<string, ReadonlyArray<number>>> = {}) =>
  fake.update((s) => ({ ...s, repos: { "o/r": { pulls: [...pulls], stacks: { ...stacks } } } }))
const setPr = (id: TaskId, n: number) =>
  Effect.gen(function* () {
    yield* (yield* Tasks).update(id, { pr_url: url(n) }, Actor.user).pipe(Effect.orDie)
    yield* (yield* Reactor).idle
    yield* (yield* GhStacks).settled
  })
const notices = (id: TaskId) =>
  Effect.map(Effect.flatMap(Threads, (t) => t.stored(id)).pipe(Effect.orDie), (s) => s.entries.flatMap((e) => (e.item.type === "notice" ? [e.item.text] : [])))
const asked = (fake: FakeGitHub) => Effect.map(fake.calls, (calls) => calls.map((c) => c.args.join(" ")))
const own = (repo: string, base: string, rev: string) =>
  Effect.map(git(repo, ["log", "--reverse", "--format=%s", `${base}..${rev}`]), (o) => o.split("\n").filter((l) => l !== ""))
const restacked = (...ids: ReadonlyArray<TaskId>) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    for (let i = 0; i < 6; i++) {
      yield* (yield* Reactor).idle
      for (const id of ids) yield* (yield* Restack).settled(id)
      for (const { id } of yield* sql<{ readonly id: TaskId }>`SELECT id FROM tasks`.pipe(Effect.orDie)) {
        yield* (yield* Runs).launched(id)
        yield* (yield* Checkpoints).settled(id)
      }
      yield* (yield* GhStacks).settled
    }
  })

describe("GitHub stacks", () => {
  test("links a level into a GitHub stack with the one below, and refuses a second sibling", (fake) =>
    Effect.gen(function* () {
      const { p } = yield* project
      const low = yield* level(p, "Low", null)
      const [up, other] = [yield* level(p, "Up", low), yield* level(p, "Other", low)]
      yield* setPulls(fake, [pullOf(2, low, "master"), pullOf(3, up, low.branch ?? ""), pullOf(4, other, low.branch ?? "")])
      yield* setPr(low.id, 2)
      assert.isNull((yield* reload(up.id)).github_stack)
      yield* setPr(up.id, 3)
      assert.strictEqual((yield* reload(up.id)).github_stack, 1)
      assert.include(yield* notices(up.id), "Its pull request is stacked on X-1's on GitHub: https://github.com/o/r/stack/1")
      assert.include(yield* asked(fake), "api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3")

      yield* setPr(other.id, 4)
      assert.isNull((yield* reload(other.id)).github_stack)
      assert.isTrue((yield* notices(other.id)).some((n) => n.startsWith("X-1's pull request has another stacked on it on GitHub already")))
      assert.isFalse((yield* asked(fake)).some((c) => c.includes("stacks/1/add")))
      yield* (yield* Tasks).update(other.id, { title: "Other 2" }, Actor.user).pipe(Effect.orDie)
      yield* (yield* Tasks).update(other.id, { pr_url: "" }, Actor.user).pipe(Effect.orDie)
      yield* setPr(other.id, 4)
      assert.strictEqual((yield* notices(other.id)).filter((n) => n.includes("another stacked on it")).length, 1)
    }))

  test("links chains bottom-up, skips unstacked bases, and links open levels on linkAll", (fake) =>
    Effect.gen(function* () {
      const { p } = yield* project
      const one = yield* level(p, "One", null)
      const two = yield* level(p, "Two", one)
      const three = yield* level(p, "Three", two)
      yield* setPulls(fake, [pullOf(3, two, one.branch ?? ""), pullOf(4, three, two.branch ?? "")])
      yield* change(two.id, { pr_url: url(3) })
      yield* setPr(three.id, 4)
      assert.isNull((yield* reload(three.id)).github_stack)
      assert.isTrue(
        (yield* notices(three.id)).some((n) =>
          n.startsWith("X-2 isn't in a stack on GitHub itself, and its pull request's base changes once the task it lands after lands"),
        ),
      )
      assert.isFalse((yield* asked(fake)).some((c) => c.includes("POST")))

      yield* setPulls(fake, [pullOf(2, one, "master"), pullOf(3, two, one.branch ?? ""), pullOf(4, three, two.branch ?? "")])
      yield* change(one.id, { pr_url: url(2) })
      yield* change(three.id, { pr_url: null })
      yield* setPr(three.id, 4)
      eq([(yield* reload(two.id)).github_stack, (yield* reload(three.id)).github_stack], [1, 1])
      eq(
        (yield* asked(fake)).filter((c) => c.includes("POST")),
        ["api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3", "api -X POST repos/o/r/stacks/1/add -F pull_requests[]=4"],
      )
    }))

  test("at a start, the open levels whose pull requests aren't in a GitHub stack are linked, in the background", (fake) =>
    Effect.gen(function* () {
      const { p } = yield* project
      const one = yield* level(p, "One", null)
      const [two, done] = [yield* level(p, "Two", one), yield* level(p, "Done", one)]
      yield* setPulls(fake, [pullOf(2, one, "master"), pullOf(3, two, one.branch ?? ""), pullOf(4, done, one.branch ?? "")])
      yield* change(one.id, { pr_url: url(2) })
      yield* change(two.id, { pr_url: url(3) })
      yield* change(done.id, { pr_url: url(4), status: "done" })
      const stacks = yield* GhStacks
      yield* stacks.linkAll
      yield* stacks.settled
      eq([(yield* reload(two.id)).github_stack, (yield* reload(done.id)).github_stack], [1, null])
      eq(
        (yield* asked(fake)).filter((c) => c.includes("POST")),
        ["api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3"],
      )
    }))

  test("a level in a GitHub stack takes in GitHub's restack, with what wasn't pushed on top", (fake) =>
    Effect.gen(function* () {
      const { p, repo, remote } = yield* project
      const low = yield* level(p, "Low", null)
      const up = yield* level(p, "Up", low)
      yield* change(up.id, { pr_url: url(3), github_stack: 9 })
      const wt = up.worktree_path ?? ""
      yield* write(wt, "up2.txt", "Up 2\n")
      yield* git(wt, ["add", "."])
      yield* git(wt, ["commit", "-q", "-m", "Up 2"])
      yield* git(repo, ["fetch", "-q", "origin"])
      const tree = yield* git(repo, ["rev-parse", `origin/${low.branch}^{tree}`])
      const squash = yield* git(repo, ["commit-tree", tree, "-p", "origin/master", "-m", "Low (#2)"])
      yield* git(repo, ["push", "-q", "origin", `${squash}:refs/heads/master`])
      const gh = `${yield* tempDir}/gh`
      yield* git(yield* tempDir, ["clone", "-q", remote, gh])
      yield* git(gh, ["checkout", "-q", "-b", "gh", `origin/${up.branch}`])
      yield* git(gh, ["-c", "user.name=GitHub", "-c", "user.email=noreply@github.com", "rebase", "-q", "--onto", "origin/master", `origin/${low.branch}`])
      const byGitHub = yield* git(gh, ["rev-parse", "HEAD"])
      yield* git(gh, ["push", "-q", "-f", "origin", `gh:${up.branch}`])
      yield* setPulls(fake, [pullOf(2, low, "master", { state: "MERGED" }), pullOf(3, up, "master", { headOid: byGitHub, stack: 9 })], { "9": [3] })
      yield* (yield* Tasks).update(low.id, { status: "done" }, Actor.user).pipe(Effect.orDie)
      yield* restacked(up.id)
      const t = yield* reload(up.id)
      eq([t.restack, t.base_branch, t.status === "needs_attention"], [null, "master", false], (yield* notices(up.id)).join("\n"))
      const branch = t.branch ?? ""
      const head = yield* git(repo, ["rev-parse", branch])
      eq(
        [yield* git(repo, ["rev-parse", `${branch}^`]), yield* git(repo, ["rev-parse", `${byGitHub}^`]), yield* git(repo, ["rev-parse", startRef(up.id)])],
        [byGitHub, squash, squash],
      )
      eq(
        [yield* own(repo, "origin/master", branch), yield* git(remote, ["rev-parse", branch]), yield* git(wt, ["rev-parse", "HEAD"])],
        [["Up", "Up 2"], head, head],
      )
      assert.isTrue(
        (yield* notices(up.id)).some((n) =>
          n.startsWith("GitHub restacked it onto master, and the board took that in (with the commits that weren't pushed yet on top)"),
        ),
      )
      assert.isFalse((yield* asked(fake)).some((c) => c.startsWith("pr edit")))
    }))

  it.effect.each([true, false])("a level in a GitHub stack is unstacked before its pull request is retargeted (recorded: %s)", (recorded) =>
    onBoard((fake) =>
      Effect.gen(function* () {
        const { p } = yield* project
        const low = yield* level(p, "Low", null)
        const up = yield* level(p, "Up", low)
        yield* setPulls(fake, [pullOf(2, low, "master", { stack: 9 }), pullOf(3, up, low.branch ?? "", { stack: 9 })], { "9": [2, 3] })
        yield* change(up.id, { pr_url: url(3), github_stack: recorded ? 9 : null })
        yield* (yield* Tasks).update(low.id, { status: "done", resolution: "wont_fix" }, Actor.user).pipe(Effect.orDie)
        yield* restacked(up.id)
        yield* (yield* MergeTargets).setTarget(up.id, "onward").pipe(Effect.orDie)
        yield* restacked(up.id)
        const calls = yield* asked(fake)
        const unstack = calls.indexOf("api -X POST repos/o/r/stacks/9/unstack")
        assert.isTrue(unstack >= 0 && unstack < calls.indexOf(`pr edit ${url(3)} --base master`), calls.join("\n"))
        eq([(yield* reload(up.id)).github_stack, (yield* fake.pull("o/r", 3))?.base], [null, "master"])
        assert.isTrue(
          (yield* notices(up.id)).some((n) => n.includes("its pull request targets master now")),
          (yield* notices(up.id)).join("\n"),
        )
      }),
    ),
  )
})
