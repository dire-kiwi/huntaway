import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import type { Project, Task } from "@huntaway/contracts"
import { fakeGitHub, fakePull, fakeSocks, git, hostEcho, tempDir, TestBoard } from "@huntaway/testing"
import type { FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { PullRequests } from "./PullRequests.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const test = <A, E>(name: string, state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, BoardEnv>) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const fake = yield* fakeGitHub({ accounts: [{ host: "github.com", login: "me", token: "tok-me", active: true }], ...state })
      return yield* body(fake).pipe(Effect.scoped, Effect.provide(TestBoard({ ghBin: fake.bin })))
    }).pipe(Effect.provide(NodeServices.layer)),
  )

const projectOnRepo = (fields: { readonly pr_preview_url?: string } = {}) =>
  Effect.gen(function* () {
    const repo = `${yield* tempDir}/repo`
    yield* (yield* FileSystem.FileSystem).makeDirectory(repo, { recursive: true }).pipe(Effect.orDie)
    yield* git(repo, ["init", "-q", "-b", "master"])
    yield* git(repo, ["commit", "-q", "--allow-empty", "-m", "init"])
    const profile = yield* (yield* Profiles).create({ name: "p" }).pipe(Effect.orDie)
    const project = yield* (yield* Projects).create({ profile_id: profile.id, name: "x", repo_path: repo, base_branch: "master" }).pipe(Effect.orDie)
    const updated = fields.pr_preview_url === undefined ? project : yield* (yield* Projects).update(project.id, fields).pipe(Effect.orDie)
    return { repo, project: updated }
  })

const newTask = (project: Project, title = "Do it") =>
  Effect.flatMap(Tasks, (tasks) => tasks.create({ project_id: project.id, title }, Actor.user)).pipe(Effect.orDie)
const updTask = (id: Task["id"], patch: Parameters<typeof Tasks.Service.update>[1]) =>
  Effect.flatMap(Tasks, (t) => t.update(id, patch, Actor.user)).pipe(Effect.orDie)
const setUp = (t: Task) => Effect.flatMap(Worktrees, (w) => w.setup(t.id)).pipe(Effect.orDie)
const write = (path: string, text: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.writeFileString(path, text)).pipe(Effect.orDie)

describe("a task's pull request", () => {
  test(
    "finds PRs where branch pushes, tracks unmerged state, and checks GitHub approval",
    {
      repos: {
        "o/mirror": { pulls: [fakePull({ number: 3, head: "ia/x-1" })] },
        "o/r": { pulls: [fakePull({ number: 9, head: "ia/x-1" }), fakePull({ number: 7, head: "x" })] },
      },
    },
    (fake) =>
      Effect.gen(function* () {
        const { repo, project } = yield* projectOnRepo()
        for (const cmd of [
          "remote add history git@github.com:o/history.git",
          "remote add origin https://github.com/o/r.git",
          "config branch.master.remote history",
          "remote set-url --push history git@github.com:o/mirror.git",
        ])
          yield* git(repo, cmd.split(" "))
        const [t, prs, projects] = [yield* newTask(project), yield* PullRequests, yield* Projects]
        assert.isNull(yield* prs.find(t.id))
        yield* change(t.id, { branch: "ia/x-1" })
        eq([yield* prs.find(t.id), (yield* reload(t.id)).pr_url], ["https://github.com/o/mirror/pull/3", "https://github.com/o/mirror/pull/3"])
        const view = (yield* fake.calls).findLast((c) => c.args[0] === "pr" && c.args[1] === "view")
        eq([view?.args, view?.as, yield* prs.find(t.id)], [["pr", "view", "ia/x-1", "--json", "url", "--repo", "o/mirror"], "me", null])

        const u = yield* newTask(project, "Another")
        yield* change(u.id, { branch: "ia/x-1" })
        yield* git(repo, ["config", "--unset", "branch.master.remote"])
        yield* git(repo, ["remote", "set-url", "--push", "origin", "git@gitlab.com:o/r.git"])
        eq([yield* prs.find(u.id), (yield* fake.calls).at(-1)?.args], ["https://github.com/o/r/pull/9", ["pr", "view", "ia/x-1", "--json", "url"]])

        yield* git(repo, ["remote", "remove", "history"])
        yield* git(repo, ["remote", "remove", "origin"])
        yield* git(repo, ["remote", "add", "origin", "git@github.com:o/r.git"])
        const w = yield* setUp(yield* newTask(project, "Work"))
        const wt = w.worktree_path ?? ""
        const isUnmerged = Effect.flatMap(reload(w.id), prs.unmerged)
        assert.isFalse(yield* isUnmerged)
        yield* write(`${wt}/notes`, "1")
        assert.isTrue(yield* isUnmerged)
        yield* git(wt, ["add", "notes"])
        yield* git(wt, ["commit", "-qm", "work"])
        assert.isTrue(yield* isUnmerged)
        const sql = yield* SqlClient.SqlClient
        yield* sql`UPDATE tasks SET task_type = 'summary' WHERE id = ${w.id}`.pipe(Effect.orDie)
        assert.isFalse(yield* isUnmerged)
        yield* sql`UPDATE tasks SET task_type = NULL WHERE id = ${w.id}`.pipe(Effect.orDie)
        const url7 = "https://github.com/o/r/pull/7"
        yield* change(w.id, { pr_url: url7 })
        assert.isTrue(yield* isUnmerged)

        const upd = (p: Parameters<typeof projects.update>[1]) => projects.update(project.id, p).pipe(Effect.orDie)
        eq(yield* prs.approval(w, null), { _tag: "NotRequired" })
        yield* (yield* Profiles).update(project.profile_id, { require_pr_approval: true }).pipe(Effect.orDie)
        eq(yield* prs.approval(w, null), {
          _tag: "Required",
          url: null,
          approved: false,
          error: "the task has no pull request yet; open one and get it approved on GitHub first",
        })
        yield* upd({ require_pr_approval: false })
        eq(yield* prs.approval(w, null), { _tag: "NotRequired" })
        yield* upd({ require_pr_approval: true })
        eq(yield* prs.approval(w, url7), { _tag: "Required", url: url7, approved: false, error: null })
        yield* fake.update((s) => ({ ...s, repos: { "o/r": { pulls: [fakePull({ number: 7, head: "x", state: "MERGED", reviewDecision: "APPROVED" })] } } }))
        eq([yield* isUnmerged, yield* prs.approval(w, url7)], [false, { _tag: "Required", url: url7, approved: true, error: null }])
        yield* upd({ pull_requests: false })
        eq(yield* prs.approval(w, url7), { _tag: "NotRequired" })
        yield* upd({ pull_requests: true })
        yield* git(repo, ["remote", "set-url", "origin", "git@gitlab.com:o/r.git"])
        eq(yield* prs.approval(w, url7), { _tag: "NotRequired" })

        yield* change(w.id, { pr_url: "https://github.com/o/r/pull/8" })
        assert.isTrue(yield* isUnmerged)
        yield* change(w.id, { pr_url: null })
        yield* git(repo, ["merge", "-q", "--no-ff", "-m", "merge", w.branch ?? ""])
        assert.isFalse(yield* isUnmerged)
      }),
  )

  test("follows preview templates, uses SOCKS proxy except localhost, and reports unreachable hosts (HE-67)", {}, () =>
    Effect.gen(function* () {
      const { project } = yield* projectOnRepo({ pr_preview_url: "https://pr-{pr}.preview.example" })
      const [t, own, done] = [yield* newTask(project), yield* newTask(project, "Own"), yield* newTask(project, "Done")]
      assert.strictEqual((yield* updTask(t.id, { pr_url: "https://github.com/o/r/pull/12" })).preview_url, "https://pr-12.preview.example")
      yield* updTask(own.id, { preview_url: "https://mine.example" })
      assert.strictEqual((yield* updTask(own.id, { pr_url: "https://github.com/o/r/pull/13" })).preview_url, "https://mine.example")
      yield* updTask(done.id, { pr_url: "https://github.com/o/r/pull/14" })
      yield* updTask(done.id, { preview_url: null, status: "done" })
      yield* (yield* Projects).update(project.id, { pr_preview_url: "https://preview.example/pr/{pr}" }).pipe(Effect.orDie)
      yield* (yield* Reactor).idle
      eq(
        [(yield* reload(t.id)).preview_url, (yield* reload(own.id)).preview_url, (yield* reload(done.id)).preview_url],
        ["https://preview.example/pr/12", "https://mine.example", null],
      )

      const site = yield* hostEcho
      const proxy = yield* fakeSocks(site.port)
      yield* (yield* HostSettings).update({ socks_proxy: proxy.url }).pipe(Effect.orDie)
      const prs = yield* PullRequests
      eq(yield* prs.previewStatus("http://pr-3.preview.test/"), { up: true, status: 200 })
      eq(yield* prs.previewStatus(`http://127.0.0.1:${site.port}/`), { up: true, status: 200 })
      eq(yield* prs.previewStatus("http://pr-4.preview.test/moved"), { up: true, status: 200 }, "a redirect is followed")
      eq(new Set(proxy.asked), new Set(["pr-3.preview.test:80", "pr-4.preview.test:80"]))
      const down = yield* prs.previewStatus("http://127.0.0.1:1/")
      eq([down.up, down.status, typeof down.error], [false, null, "string"])
    }),
  )
})
