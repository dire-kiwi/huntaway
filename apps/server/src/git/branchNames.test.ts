import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit } from "effect"
import { git, gitRepo, tempDir, TestBoard } from "@huntaway/testing"
import type { NewTask, Project, Task } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { PenRepo } from "../tasks/PenRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { branchNamesOf } from "./branchNames.ts"
import * as H from "./tests/helpers.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const board = Effect.gen(function* () {
  const profile = yield* (yield* Profiles).create({ name: "me" })
  const one = (key: string) =>
    Effect.flatMap(gitRepo, (repo) => Effect.map(H.projectOn(repo, { key, base_branch: "main", profile_id: profile.id }), (project) => ({ project, repo })))
  return { a: yield* one("API"), b: yield* one("WEB"), c: yield* one("DOC") }
}).pipe(Effect.orDie)

const create = (input: NewTask) => Effect.flatMap(Tasks, (tasks) => tasks.create(input, Actor.user))
const projectTasks = (project: Project) => Effect.flatMap(Tasks, (tasks) => tasks.list({ _tag: "ByProject", project_id: project.id })).pipe(Effect.orDie)
const only = (project: Project) =>
  Effect.flatMap(projectTasks(project), (list) => (list.length === 1 && list[0] !== undefined ? Effect.succeed(list[0]) : Effect.die(`${list.length} tasks`)))
const followerIn = (project: Project, lead: Task) =>
  Effect.flatMap(projectTasks(project), (list) => {
    const found = list.find((t) => t.lead_id === lead.id)
    return found === undefined ? Effect.die(`no task of ${project.key} has ${lead.key} for its lead`) : Effect.succeed(found)
  })
const view = (t: Task) => [t.key, t.title, t.description, t.status, t.branch, t.set_branch ?? null, t.lead_id ?? null, t.use_worktree]
const reason = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.flip(effect), (e) =>
    "detail" in e && typeof e.detail === "string" ? e.detail : "reason" in e && typeof e.reason === "string" ? e.reason : e._tag,
  )

describe("a repository's branch names", () => {
  it("are its local and remote branches, without the remote (the longest that fits) and its HEAD", () => {
    const refs = [
      "refs/heads/main",
      "refs/heads/ia/he-1-x",
      "refs/remotes/origin/HEAD",
      "refs/remotes/origin/main",
      "refs/remotes/origin/ia/he-2-y/z",
      "refs/remotes/my/fork/feature",
      "refs/remotes/gone/old",
      "refs/tags/v1",
    ]
    assert.deepStrictEqual(branchNamesOf(refs, ["origin", "my", "my/fork"]), ["main", "ia/he-1-x", "ia/he-2-y/z", "feature", "old"])
    assert.deepStrictEqual(branchNamesOf([], []), [])
  })
})

describe("a set of tasks across repositories", () => {
  live("is one task per repository on one branch name free in all of them, in one pen, and their worktrees are set up on it", function* () {
    const { a, b, c } = yield* board
    const base = "ia/api-1-api-and-client"
    yield* git(a.repo, ["branch", base])
    yield* git(b.repo, ["remote", "add", "origin", `${a.repo}-nowhere`])
    yield* git(b.repo, ["update-ref", `refs/remotes/origin/${base}-2/x`, "HEAD"])
    yield* git(c.repo, ["branch", `${base}-3`])

    const lead = yield* create({ project_id: a.project.id, title: "API and client", description: "Both ends", also_in: ["web", c.project.id], start: false })
    const [l, x, y] = [yield* only(a.project), yield* only(b.project), yield* only(c.project)]
    assert.deepStrictEqual([lead, l, x, y].map(view), [
      ["API-1", "API and client", "Both ends", "todo", null, `${base}-4`, null, true],
      ["API-1", "API and client", "Both ends", "todo", null, `${base}-4`, null, true],
      ["WEB-1", "API and client", "Both ends", "todo", null, `${base}-4`, lead.id, true],
      ["DOC-1", "API and client", "Both ends", "todo", null, `${base}-4`, lead.id, true],
    ])
    const pen = lead.pen_id === null ? null : yield* (yield* PenRepo).get(lead.pen_id)
    assert.deepStrictEqual([pen?.name, x.pen_id, y.pen_id], ["API and client", lead.pen_id, lead.pen_id])

    for (const [t, repo] of [
      [lead, a.repo],
      [x, b.repo],
    ] as const) {
      const set = yield* H.setUp(t.id)
      H.eq([set.branch, set.worktree_path?.endsWith(t.id === lead.id ? "/1-api-and-client-4" : "/1-api-1-api-and-client-4")], [`${base}-4`, true])
      assert.strictEqual(yield* git(set.worktree_path ?? "", ["rev-parse", "--abbrev-ref", "HEAD"]), `${base}-4`)
      assert.strictEqual(yield* git(repo, ["rev-parse", `${base}-4`]), yield* git(repo, ["rev-parse", "main"]))
    }

    const second = yield* create({ project_id: a.project.id, title: "API and client", also_in: ["WEB"], pen: "Shared" })
    const shared = second.pen_id === null ? null : yield* (yield* PenRepo).get(second.pen_id)
    assert.deepStrictEqual([second.set_branch, shared?.name], ["ia/api-2-api-and-client", "Shared"])
  })

  live("is made all together or not at all", function* () {
    const { a, b, c } = yield* board
    yield* git(c.repo, ["branch", "ia"])
    assert.strictEqual(
      yield* reason(create({ project_id: a.project.id, title: "API and client", also_in: ["WEB", "DOC"] })),
      "ia/api-1-api-and-client and its -2 to -50 are all taken in the set's repositories",
    )
    assert.deepStrictEqual([...(yield* projectTasks(a.project)), ...(yield* projectTasks(b.project))], [])
    assert.isNull(yield* (yield* PenRepo).byName(a.project.profile_id, "API and client"))
    assert.strictEqual((yield* create({ project_id: a.project.id, title: "One" })).key, "API-1")

    const d = yield* H.projectOn(yield* tempDir, { key: "PLAIN", base_branch: null, profile_id: a.project.profile_id })
    assert.match(
      yield* reason(create({ project_id: a.project.id, title: "Two", also_in: ["WEB", d.id] })),
      /plain doesn't use worktrees|can't read the branches of plain/,
    )
    assert.strictEqual((yield* projectTasks(b.project)).length, 0)

    for (const [alsoIn, msg] of [
      [["Z"], 'no project "Z" on this board'],
      [["API"], "api is the set's own project: name only the others"],
      [["WEB", "web"], "web is named twice"],
    ] as const) {
      assert.strictEqual(yield* reason(create({ project_id: a.project.id, title: "Two", also_in: alsoIn })), msg)
    }
    yield* H.mkdir(`${b.repo}/sub`)
    for (const [key, path] of [
      ["SAME", b.repo],
      ["INSIDE", `${b.repo}/sub`],
    ] as const) {
      yield* H.projectOn(path, { key, base_branch: null, profile_id: a.project.profile_id })
      assert.strictEqual(
        yield* reason(create({ project_id: a.project.id, title: "Two", also_in: ["WEB", key] })),
        `web and ${key.toLowerCase()} are on the same repository, and a set has one task per repository: leave one out`,
      )
    }
    assert.strictEqual((yield* projectTasks(b.project)).length, 0)
  })

  live("has its tasks as unstarted as any until their worktrees are set up", function* () {
    const { a, b } = yield* board
    const lead = yield* create({ project_id: a.project.id, title: "API and client", also_in: ["WEB"] })
    const other = yield* only(b.project)
    const branch = "ia/api-1-api-and-client"

    const child = yield* create({ project_id: b.project.id, title: "Child", merges_into: other.id })
    const set = yield* H.setUp(child.id)
    assert.deepStrictEqual([set.branch, set.base_branch, (yield* H.getTask(other.id)).branch], ["ia/web-2-child", branch, branch])

    const plain = yield* create({ project_id: a.project.id, title: "Plain" })
    const moved = [yield* H.patchTask(plain.id, { status: "ready_for_merge" }), yield* H.patchTask(lead.id, { status: "ready_for_merge" })]
    H.eq(
      moved.map((t) => [t.status, t.merging]),
      [
        ["done", false],
        ["done", false],
      ],
    )

    yield* H.updateProject(b.project.id, { setup_script: "exit 1" })
    const renamed = yield* create({ project_id: a.project.id, title: "Rename me", also_in: ["WEB"] })
    const follower = yield* followerIn(b.project, renamed)
    assert.isTrue(Exit.isFailure(yield* Effect.exit(H.setUp(follower.id))))
    const folder = `/${follower.number}-${(renamed.set_branch ?? "").slice("ia/".length)}`
    assert.deepStrictEqual([renamed.set_branch, (yield* H.getTask(follower.id)).worktree_path?.endsWith(folder)], ["ia/api-3-rename-me", true])
    yield* H.updateProject(b.project.id, { setup_script: "" })
    yield* H.patchTask(follower.id, { title: "Client side" })
    const again = yield* H.setUp(follower.id)
    assert.deepStrictEqual([again.worktree_state, again.branch, again.worktree_path?.endsWith(folder)], ["ready", "ia/api-3-rename-me", true])

    const fan = yield* create({ project_id: a.project.id, title: "Fanned", also_in: ["WEB"], fanout_id: "fan1" })
    const fanned = (yield* projectTasks(b.project)).find((t) => t.lead_id === fan.id)
    assert.deepStrictEqual([fan.fanout_id, fanned?.fanout_id], ["fan1", null])

    const next = yield* create({ project_id: a.project.id, title: "Next", also_in: ["WEB"] })
    yield* H.patchTask(next.id, { base_branch: "nowhere" })
    assert.isTrue(Exit.isFailure(yield* Effect.exit(H.setUp(next.id))))
    assert.strictEqual((yield* H.getTask(next.id)).worktree_state, "error")
    yield* H.patchTask(next.id, { base_branch: "main" })
    assert.strictEqual((yield* H.setUp(next.id)).branch, "ia/api-5-next")
  })
})
