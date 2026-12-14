import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, type Scope } from "effect"
import { Headers } from "effect/http"
import { RpcMiddleware, RpcTest } from "effect/rpc"
import { Auth, LearningRpcs, ObjectiveId, ProfileId, ProjectId, QuestionId, SubjectId, Timestamp } from "@huntaway/contracts"
import { gitRepo, TestBoard } from "@huntaway/testing"
import { LearningRepo } from "../learning/LearningRepo.ts"
import { Db } from "../platform/Db.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { AuthLive } from "./AuthLive.ts"
import { LearningHandlers } from "./learning.ts"

const BoardToken = RpcMiddleware.layerClient(Auth, ({ next, request }) =>
  next({ ...request, headers: Headers.set(request.headers, "authorization", "Bearer test-token") }),
)
const TestLayer = Layer.mergeAll(LearningHandlers, AuthLive, BoardToken).pipe(Layer.provideMerge(TestBoard({ noAgents: true })))
type Env = Layer.Success<typeof TestLayer> | Scope.Scope
const makeClient = RpcTest.makeClient(LearningRpcs)
type Client = Effect.Success<typeof makeClient>
const AT = Timestamp.make("2026-11-29T00:00:00.000Z")
const flipTag = <A, E extends { readonly _tag: string }, R>(eff: Effect.Effect<A, E, R>) => Effect.map(Effect.flip(eff), (e) => e._tag)

const test = (name: string, f: (c: Client) => Generator<Effect.Effect<unknown, object | string | void, Env>, void, never>) =>
  it.effect(name, () => Effect.flatMap(makeClient, (c) => Effect.gen(() => f(c))).pipe(Effect.scoped, Effect.provide(TestLayer)))

describe("the learning RPCs", () => {
  test("are unavailable while the experiment is off", function* (c) {
    const me = yield* (yield* Profiles).create({ name: "me" })
    const e = yield* c["learning.subjects"]({ profile_id: me.id }).pipe(Effect.flip)
    assert.strictEqual(e._tag === "Unavailable" ? e.what : e._tag, "learning")
    assert.strictEqual(yield* flipTag(c["learning.create"]({ subject: { project_id: ProjectId.make("p"), name: "X" } })), "Unavailable")
  })

  test("make, read, change and remove a subject, its answer keys kept back until marked", function* (c) {
    yield* (yield* HostSettings).update({ experiments: ["learning"] })
    const me = yield* (yield* Profiles).create({ name: "me" })
    const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: yield* gitRepo })
    const s = yield* c["learning.create"]({ subject: { project_id: project.id, name: "The language", scope: "Charts" } })
    assert.deepStrictEqual([s.name, s.scope, s.task_id !== null, s.build_model], ["The language", "Charts", true, null])
    const [repo, db] = [yield* LearningRepo, yield* Db]
    const o = yield* db.tx(
      repo.insertObjective(
        {
          id: ObjectiveId.make("o1"),
          subject_id: s.id,
          text: "Read a chart",
          core: true,
          refs: ["spec/execution.md"],
          kinds: ["read"],
          check: null,
          retired: false,
        },
        AT,
      ),
    )
    const qBase = {
      id: QuestionId.make("q1"),
      subject_id: s.id,
      objectives: [o.id],
      kind: "predict" as const,
      final: false,
      options: null,
      starter: null,
      language: null,
    }
    const q = yield* db.tx(
      repo.insertQuestion(
        {
          ...qBase,
          prompt: "Which state does Checkout end in?",
          expected: "Failed, with attempts 3",
          check: "roadbook run checkout.road --events down,down,down,down",
          commit: "abc1234",
          request_id: "r1",
        },
        AT,
      ),
    )
    let read = yield* c["learning.subject"]({ id: s.id })
    assert.deepStrictEqual(
      read.questions.map((x) => [x.prompt, x.expected, x.check, x.request_id]),
      [["Which state does Checkout end in?", null, null, "r1"]],
    )
    const objs = read.objectives.map((x) => [x.number, x.refs, x.level, x.needs])
    assert.deepStrictEqual(objs, [[1, ["spec/execution.md"], "new", { answers: 2, other_than: [], applied: false }]])
    yield* repo.updateQuestion(q.id, { answer: "Failed", answered_at: AT, mark: "partly", feedback: "attempts?", marked_at: AT })
    read = yield* c["learning.subject"]({ id: s.id })
    assert.deepStrictEqual(
      read.questions.map((x) => [x.expected, x.mark]),
      [["Failed, with attempts 3", "partly"]],
    )
    const byProj = (yield* c["learning.subjects"]({ project_id: project.id })).map((x) => [x.name, x.levels])
    assert.deepStrictEqual(byProj, [["The language", { new: 0, shaky: 1, solid: 0 }]])
    assert.strictEqual((yield* c["learning.subjects"]({ profile_id: me.id })).length, 1)
    assert.strictEqual(yield* flipTag(c["learning.subjects"]({})), "Invalid")
    assert.strictEqual(yield* flipTag(c["learning.subjects"]({ project_id: project.id, profile_id: me.id })), "Invalid")
    const gone = yield* c["learning.subject"]({ id: SubjectId.make("gone") }).pipe(Effect.flip)
    const noProj = yield* c["learning.subjects"]({ project_id: ProjectId.make("nope") }).pipe(Effect.flip)
    const twice = yield* c["learning.create"]({ subject: { project_id: project.id, name: "the language" } }).pipe(Effect.flip)
    assert.deepStrictEqual(gone._tag === "NotFound" ? [gone.what, gone.id] : gone._tag, ["subject", "gone"])
    assert.strictEqual(noProj._tag === "NotFound" ? noProj.what : noProj._tag, "project")
    assert.strictEqual(twice._tag === "Conflict" ? twice.reason : twice._tag, "duplicate_name")
    assert.strictEqual(yield* flipTag(c["learning.update"]({ id: s.id, patch: { status: "known" } })), "Invalid")
    assert.strictEqual((yield* c["learning.update"]({ id: s.id, patch: { guide: "learning-roadbook-language" } })).guide, "learning-roadbook-language")
    assert.strictEqual((yield* c["learning.update"]({ id: s.id, patch: { build_model: "opus" } })).build_model, "opus")
    assert.isNull((yield* c["learning.update"]({ id: s.id, patch: { build_model: null } })).build_model)
    const two = yield* c["learning.create"]({ subject: { project_id: project.id, name: "Two models", model: "sonnet", build_model: "opus" } })
    assert.strictEqual((yield* c["learning.subject"]({ id: two.id })).subject.build_model, "opus")
    yield* c["learning.remove"]({ id: two.id })
    const alone = yield* c["learning.create"]({ subject: { profile_id: me.id, name: "Rocket engines" } })
    assert.deepStrictEqual([alone.project_id, alone.profile_id, alone.task_id !== null], [null, me.id, true])
    const byProf = (yield* c["learning.subjects"]({ profile_id: me.id })).map((x) => [x.name, x.project_id])
    assert.deepStrictEqual(byProf, [
      ["The language", project.id],
      ["Rocket engines", null],
    ])
    assert.strictEqual((yield* c["learning.subjects"]({ project_id: project.id })).length, 1)
    const again = yield* c["learning.create"]({ subject: { profile_id: me.id, name: "rocket engines" } }).pipe(Effect.flip)
    const noProf = yield* c["learning.create"]({ subject: { profile_id: ProfileId.make("nope"), name: "X" } }).pipe(Effect.flip)
    assert.strictEqual(again._tag === "Conflict" ? again.reason : again._tag, "duplicate_name")
    assert.strictEqual(yield* flipTag(c["learning.create"]({ subject: { name: "No one's" } })), "Invalid")
    assert.strictEqual(noProf._tag === "NotFound" ? noProf.what : noProf._tag, "profile")
    yield* c["learning.remove"]({ id: alone.id })
    yield* c["learning.remove"]({ id: s.id })
    assert.deepStrictEqual(yield* c["learning.subjects"]({ project_id: project.id }), [])
    assert.isNull(yield* (yield* TaskRepo).get(s.task_id ?? assert.fail("no thread")))
    assert.strictEqual(yield* flipTag(c["learning.remove"]({ id: s.id })), "NotFound")
  })
})
