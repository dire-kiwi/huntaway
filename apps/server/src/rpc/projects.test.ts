import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, type Scope } from "effect"
import { Headers } from "effect/http"
import { RpcMiddleware, RpcTest } from "effect/rpc"
import { Auth, HostRpcGroup, ProjectId, ProjectRpcs } from "@huntaway/contracts"
import { gitRepo, TestBoard } from "@huntaway/testing"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { AuthLive } from "./AuthLive.ts"
import { HostHandlers } from "./host.ts"
import { ProjectHandlers } from "./projects.ts"

const BoardToken = RpcMiddleware.layerClient(Auth, ({ next, request }) =>
  next({ ...request, headers: Headers.set(request.headers, "authorization", "Bearer test-token") }),
)
const TestLayer = Layer.mergeAll(HostHandlers, ProjectHandlers, AuthLive, BoardToken).pipe(Layer.provideMerge(TestBoard()))
type Env = Layer.Success<typeof TestLayer> | Scope.Scope
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(TestLayer)))

const makeProject = Effect.gen(function* () {
  const [me, repo] = [yield* (yield* Profiles).create({ name: "me" }), yield* gitRepo]
  return { repo, project: yield* (yield* Projects).create({ profile_id: me.id, name: "Web", key: "WEB", repo_path: repo }) }
})

describe("the Prompts tab's RPCs", () => {
  test("host.defaultPrompts gives the start, review and merge instructions", function* () {
    const defaults = yield* (yield* RpcTest.makeClient(HostRpcGroup))["host.defaultPrompts"]()
    assert.strictEqual(defaults.start_prompt, "Start working on this task.")
    assert.isTrue(defaults.review_prompt.startsWith("Look for correctness problems"), defaults.review_prompt)
    assert.isTrue(defaults.merge_prompt.startsWith("Commit any outstanding work"), defaults.merge_prompt)
  })

  test("projects.get re-checks the folder; projects.systemPrompt previews a new thread and fails for missing project", function* () {
    const client = yield* RpcTest.makeClient(ProjectRpcs)
    const { repo, project } = yield* makeProject
    assert.deepStrictEqual([project.is_git, project.has_commits], [true, true])
    const preview = yield* client["projects.systemPrompt"]({ id: project.id, options: {} })
    assert.deepStrictEqual([preview.runtime, preview.permission_mode], ["claude", "default"])
    assert.isTrue(preview.text.startsWith('You are an agent working on task WEB-1 ("Task title")'), preview.text)
    const codex = yield* client["projects.systemPrompt"]({ id: project.id, options: { runtime: "codex", permission_mode: "plan", worktree: false } })
    assert.deepStrictEqual([codex.runtime, codex.permission_mode], ["codex", "plan"])
    assert.isTrue(codex.text.includes("You are in plan mode") && !codex.text.includes("worktree at"), codex.text)
    const gone = yield* client["projects.systemPrompt"]({ id: ProjectId.make("gone"), options: {} }).pipe(Effect.flip)
    assert.deepStrictEqual(gone._tag === "NotFound" ? [gone.what, gone.id] : gone._tag, ["project", "gone"])
    yield* (yield* FileSystem.FileSystem).remove(`${repo}/.git`, { recursive: true })
    const read = yield* client["projects.get"]({ id: project.id })
    assert.deepStrictEqual([read.is_git, read.has_commits], [false, false])
  })
})
