import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Result } from "effect"
import { SqlClient } from "effect/sql"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { fakeGitHub, fakePull, git, TestBoard } from "@huntaway/testing"
import type { FakeGhCall, FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { Actor } from "../platform/Changes.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Projects } from "../projects/Projects.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { readGraph } from "../workflows/read.ts"
import { WorkflowEngine } from "../workflows/WorkflowEngine.ts"
import { Workflows } from "../workflows/Workflows.ts"
import { WorkflowStore } from "../workflows/WorkflowStore.ts"
import { MergedWatcher } from "./MergedWatcher.ts"
import { initProject, notices } from "./tests/rows.ts"

Object.assign(process.env, { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" })
const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)

const onBoard = <A, E, R>(state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, R>) =>
  Effect.flatMap(fakeGitHub(state), (fake) => body(fake).pipe(Effect.scoped, Effect.provide(TestBoard({ ghBin: fake.bin })))).pipe(
    Effect.provide(NodeServices.layer),
  )

const github = (states: Readonly<Record<number, string>>, more: Partial<FakeGitHubState> = {}): FakeGitHubState => ({
  accounts: [{ host: "github.com", login: "me", token: "tok-me", active: true }],
  repos: { "o/r": { pulls: Object.entries(states).map(([n, state]) => fakePull({ number: Number(n), head: `b${n}`, state })) } },
  ...more,
})

const setState = (fake: FakeGitHub, n: number, state: string) =>
  fake.update((s) => ({
    ...s,
    repos: { ...s.repos, "o/r": { pulls: [...(s.repos?.["o/r"]?.pulls ?? []).filter((p) => p.number !== n), fakePull({ number: n, head: `b${n}`, state })] } },
  }))

const taskInReview = (project: Project, url: string) =>
  Effect.gen(function* () {
    const created = yield* (yield* Tasks).create({ project_id: project.id, title: "Do it" }, Actor.user).pipe(Effect.orDie)
    const t = yield* (yield* Worktrees).setup(created.id).pipe(Effect.orDie)
    const wt = t.worktree_path ?? ""
    yield* (yield* FileSystem.FileSystem).writeFileString(`${wt}/a`, "a").pipe(Effect.orDie)
    yield* git(wt, ["add", "a"])
    yield* git(wt, ["commit", "-qm", "a"])
    yield* change(t.id, { status: "in_review", pr_url: url })
    return yield* reload(t.id)
  })

const check = Effect.flatMap(MergedWatcher, (w) => w.check)
const queries = (fake: FakeGitHub) =>
  Effect.map(fake.calls, (calls) =>
    calls
      .filter((c: FakeGhCall) => c.args[0] === "api" && c.args[1] === "graphql")
      .map(
        (c) =>
          [
            c.as,
            c.args.includes("--hostname") ? (c.args[c.args.indexOf("--hostname") + 1] ?? "") : "github.com",
            c.args.filter((a) => /^p\d+=/.test(a)).map((a) => Number(a.slice(a.indexOf("=") + 1))),
          ] as const,
      ),
  )

const closedNotices = (said: ReadonlyArray<string>) => said.filter((e) => e.includes("closed on GitHub")).length
const URL7 = "https://github.com/o/r/pull/7"
const URL8 = "https://github.com/o/r/pull/8"

describe("the merged watcher", () => {
  it.effect("a task whose pull request is merged is done, and its worktree removed", () =>
    onBoard(github({ 7: "OPEN" }), (fake) =>
      Effect.gen(function* () {
        const { repo, project } = yield* initProject()
        const t = yield* taskInReview(project, URL7)
        yield* check
        eq([(yield* reload(t.id)).status, yield* queries(fake)], ["in_review", [["me", "github.com", [7]]]])

        yield* setState(fake, 7, "MERGED")
        yield* check
        const done = yield* reload(t.id)
        const said = yield* notices(t.id)
        eq([done.status, done.resolution, done.worktree_state], ["done", "done", "ready"])
        assert.include(said, "PR #7 was merged on GitHub, so the task is done.")
        assert.isTrue(
          said.some((e) => e.startsWith("The worktree was kept: its work isn't merged into master")),
          said.join("\n"),
        )

        yield* check
        assert.strictEqual((yield* queries(fake)).length, 2)
        yield* change(t.id, { status: "in_review" })
        yield* check
        eq([(yield* queries(fake)).length, (yield* reload(t.id)).status], [3, "in_review"])

        const t2 = yield* taskInReview(project, URL8)
        yield* git(repo, ["merge", "-q", "--no-ff", "-m", "merge", t2.branch ?? ""])
        yield* setState(fake, 8, "MERGED")
        yield* check
        const done2 = yield* reload(t2.id)
        eq(
          [done2.status, done2.worktree_state, yield* (yield* FileSystem.FileSystem).exists(t2.worktree_path ?? "").pipe(Effect.orDie)],
          ["done", "none", false],
        )
      }),
    ),
  )

  it.effect("a closed pull request flags the task once, and skips busy, merging, or opted-out tasks", () =>
    onBoard(github({ 7: "CLOSED", 8: "MERGED" }), (fake) =>
      Effect.gen(function* () {
        const { project } = yield* initProject()
        const t = yield* taskInReview(project, URL7)
        yield* check
        const flagged = yield* reload(t.id)
        eq([flagged.status, flagged.attention_reason], ["needs_attention", "PR #7 was closed on GitHub without being merged"])
        yield* change(t.id, { status: "in_review", attention_reason: null })
        yield* check
        assert.strictEqual((yield* reload(t.id)).status, "in_review")
        for (const state of ["OPEN", "CLOSED"]) {
          yield* setState(fake, 7, state)
          yield* check
        }
        eq([(yield* reload(t.id)).status, closedNotices(yield* notices(t.id))], ["needs_attention", 2])
        yield* change(t.id, { attention_reason: "Which colour?" })
        for (const state of ["OPEN", "CLOSED"]) {
          yield* setState(fake, 7, state)
          yield* check
        }
        const now = yield* reload(t.id)
        eq([now.status, now.attention_reason, closedNotices(yield* notices(t.id))], ["needs_attention", "Which colour?", 3])

        const p2 = (yield* initProject({ name: "y" })).project
        const t2 = yield* taskInReview(p2, URL8)
        yield* change(t.id, { status: "done" })
        const before = (yield* queries(fake)).length
        for (const columns of [{ running: true }, { merging: true }]) {
          yield* change(t2.id, columns)
          yield* check
          yield* change(t2.id, { running: false, merging: false })
        }
        const projects = yield* Projects
        yield* projects.update(p2.id, { done_when_merged: false }).pipe(Effect.orDie)
        yield* check
        assert.strictEqual((yield* queries(fake)).length, before)
        yield* projects.update(p2.id, { done_when_merged: true }).pipe(Effect.orDie)
        yield* check
        assert.strictEqual((yield* reload(t2.id)).status, "done")
      }),
    ),
  )

  it.effect("reads each account's pull requests together, as that account, leaving no token copy", () =>
    onBoard(
      github(
        { 1: "OPEN", 2: "MERGED", 3: "OPEN" },
        {
          accounts: [
            { host: "github.com", login: "me", token: "tok-me", active: true },
            { host: "github.com", login: "alice", token: "tok-alice" },
            { host: "acme.ghe.com", login: "bob", token: "tok-bob", active: true },
          ],
        },
      ),
      (fake) =>
        Effect.gen(function* () {
          const [work, home] = [yield* initProject({ name: "work" }), yield* initProject({ name: "home" })]
          yield* (yield* SqlClient.SqlClient)`UPDATE profiles SET github_account = 'alice' WHERE id = ${work.project.profile_id}`.pipe(Effect.orDie)
          const [a, b, b2, c] = [
            yield* taskInReview(work.project, "https://github.com/o/r/pull/1"),
            yield* taskInReview(work.project, "https://github.com/o/r/pull/2"),
            yield* taskInReview(work.project, "https://github.com/o/r/pull/2"),
            yield* taskInReview(home.project, "https://github.com/o/r/pull/3"),
          ]
          yield* (yield* Projects).update(home.project.id, { github_account: "acme.ghe.com/bob" }).pipe(Effect.orDie)
          const d = yield* taskInReview(home.project, "https://acme.ghe.com/o/r/pull/4")
          yield* check
          eq(
            (yield* queries(fake)).toSorted((x, y) => String(x).localeCompare(String(y))),
            [
              ["alice", "github.com", [1, 2]],
              ["bob", "acme.ghe.com", [4]],
            ],
          )
          const statuses: Array<Task["status"]> = []
          for (const t of [a, b, b2, c, d]) statuses.push((yield* reload(t.id)).status)
          eq(statuses, ["in_review", "done", "done", "in_review", "in_review"])
          eq(yield* (yield* FileSystem.FileSystem).readDirectory(`${(yield* ServerConfig).cacheDir}/huntaway/gh-account`).pipe(Effect.orDie), [])
        }),
    ),
  )

  it.effect("a task its pull request moves starts the workflows of its new column", () =>
    onBoard(github({ 7: "OPEN", 8: "OPEN" }), (fake) =>
      Effect.gen(function* () {
        const { project } = yield* initProject()
        const [a, b] = [yield* taskInReview(project, URL7), yield* taskInReview(project, URL8)]
        yield* (yield* SqlClient.SqlClient)`UPDATE projects SET use_workflows = 1 WHERE id = ${project.id}`.pipe(Effect.orDie)
        const on = (status: string) => {
          const g = readGraph({
            nodes: [
              { id: "t", kind: "column", status },
              { id: "c", kind: "condition", check: "has_pr" },
            ],
            edges: [{ from: "t", port: "done", to: "c" }],
          })
          return Result.isFailure(g)
            ? Effect.die(g.failure)
            : Effect.flatMap(Workflows, (w) => w.create({ project_id: project.id, name: status, graph: g.success })).pipe(Effect.orDie)
        }
        const [done, flagged] = [yield* on("done"), yield* on("needs_attention")]
        yield* setState(fake, 7, "MERGED")
        yield* setState(fake, 8, "CLOSED")
        yield* check
        for (let i = 0; i < 4; i++) {
          yield* (yield* Reactor).idle
          yield* (yield* WorkflowEngine).idle
        }
        eq([(yield* reload(a.id)).status, (yield* reload(b.id)).status], ["done", "needs_attention"])
        const store = yield* WorkflowStore
        const ran = (w: { readonly id: string }, t: TaskId) => Effect.map(store.runsOfTask(t), (rs) => rs.find((r) => r.workflow_id === w.id)?.state ?? null)
        eq([yield* ran(done, a.id), yield* ran(flagged, b.id), yield* ran(done, b.id), yield* ran(flagged, a.id)], ["done", "done", null, null])
      }),
    ),
  )
})
