import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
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

// The `learning` RPCs (HE-127) through the RPC server in process: refused while the experiment is off, the service's
// errors as the contract's, and a question's answer key left out of what the client gets until it's marked.

const BoardToken = RpcMiddleware.layerClient(Auth, ({ next, request }) =>
  next({ ...request, headers: Headers.set(request.headers, "authorization", "Bearer test-token") }),
)

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  effect.pipe(Effect.scoped, Effect.provide(Layer.mergeAll(LearningHandlers, AuthLive, BoardToken).pipe(Layer.provideMerge(TestBoard({ noAgents: true })))))

const AT = Timestamp.make("2026-11-29T00:00:00.000Z")

describe("the learning RPCs", () => {
  it.effect("are unavailable while the experiment is off", () =>
    run(
      Effect.gen(function* () {
        const client = yield* RpcTest.makeClient(LearningRpcs)
        const me = yield* (yield* Profiles).create({ name: "me" })
        const e = yield* client["learning.subjects"]({ profile_id: me.id }).pipe(Effect.flip)
        assert.deepStrictEqual(e._tag === "Unavailable" ? e.what : e._tag, "learning")
        const made = yield* client["learning.create"]({ subject: { project_id: ProjectId.make("p"), name: "X" } }).pipe(Effect.flip)
        assert.strictEqual(made._tag, "Unavailable")
      }),
    ),
  )

  it.effect("make, read, change and remove a subject, its answer keys kept back until marked", () =>
    run(
      Effect.gen(function* () {
        yield* (yield* HostSettings).update({ experiments: ["learning"] })
        const client = yield* RpcTest.makeClient(LearningRpcs)
        const me = yield* (yield* Profiles).create({ name: "me" })
        const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: yield* gitRepo })
        const s = yield* client["learning.create"]({ subject: { project_id: project.id, name: "The language", scope: "Charts" } })
        assert.deepStrictEqual([s.name, s.scope, s.task_id !== null], ["The language", "Charts", true])
        // One question, open: the client gets no answer key or check.
        const repo = yield* LearningRepo
        const o = yield* (yield* Db).tx(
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
        const q = yield* (yield* Db).tx(
          repo.insertQuestion(
            {
              id: QuestionId.make("q1"),
              subject_id: s.id,
              objectives: [o.id],
              kind: "predict",
              final: false,
              prompt: "Which state does Checkout end in?",
              options: null,
              starter: null,
              language: null,
              expected: "Failed, with attempts 3",
              check: "roadbook run checkout.road --events down,down,down,down",
              commit: "abc1234",
              request_id: "r1",
            },
            AT,
          ),
        )
        let read = yield* client["learning.subject"]({ id: s.id })
        assert.deepStrictEqual(
          read.questions.map((x) => [x.prompt, x.expected, x.check, x.request_id]),
          [["Which state does Checkout end in?", null, null, "r1"]],
        )
        assert.deepStrictEqual(
          read.objectives.map((x) => [x.number, x.refs, x.level, x.needs]),
          [[1, ["spec/execution.md"], "new", { answers: 2, other_than: [], applied: false }]],
        )
        // Marked, it has them.
        yield* repo.updateQuestion(q.id, { answer: "Failed", answered_at: AT, mark: "partly", feedback: "attempts?", marked_at: AT })
        read = yield* client["learning.subject"]({ id: s.id })
        assert.deepStrictEqual(
          read.questions.map((x) => [x.expected, x.mark]),
          [["Failed, with attempts 3", "partly"]],
        )
        // Listed for the project and the profile; exactly one of the two is asked for.
        assert.deepStrictEqual(
          (yield* client["learning.subjects"]({ project_id: project.id })).map((x) => [x.name, x.levels]),
          [["The language", { new: 0, shaky: 1, solid: 0 }]],
        )
        assert.strictEqual((yield* client["learning.subjects"]({ profile_id: me.id })).length, 1)
        assert.strictEqual((yield* client["learning.subjects"]({}).pipe(Effect.flip))._tag, "Invalid")
        assert.strictEqual((yield* client["learning.subjects"]({ project_id: project.id, profile_id: me.id }).pipe(Effect.flip))._tag, "Invalid")
        // The service's errors as the contract's.
        const gone = yield* client["learning.subject"]({ id: SubjectId.make("gone") }).pipe(Effect.flip)
        assert.deepStrictEqual(gone._tag === "NotFound" ? [gone.what, gone.id] : gone._tag, ["subject", "gone"])
        const noProject = yield* client["learning.subjects"]({ project_id: ProjectId.make("nope") }).pipe(Effect.flip)
        assert.deepStrictEqual(noProject._tag === "NotFound" ? noProject.what : noProject._tag, "project")
        const twice = yield* client["learning.create"]({ subject: { project_id: project.id, name: "the language" } }).pipe(Effect.flip)
        assert.deepStrictEqual(twice._tag === "Conflict" ? twice.reason : twice._tag, "duplicate_name")
        assert.strictEqual((yield* client["learning.update"]({ id: s.id, patch: { status: "known" } }).pipe(Effect.flip))._tag, "Invalid")
        assert.strictEqual((yield* client["learning.update"]({ id: s.id, patch: { guide: "learning-roadbook-language" } })).guide, "learning-roadbook-language")
        // HE-134: the model its guide and questions are built on, over the wire: none until it's given one, and cleared with null.
        assert.isNull(s.build_model)
        assert.strictEqual((yield* client["learning.update"]({ id: s.id, patch: { build_model: "opus" } })).build_model, "opus")
        assert.isNull((yield* client["learning.update"]({ id: s.id, patch: { build_model: null } })).build_model)
        const two = yield* client["learning.create"]({ subject: { project_id: project.id, name: "Two models", model: "sonnet", build_model: "opus" } })
        assert.strictEqual((yield* client["learning.subject"]({ id: two.id })).subject.build_model, "opus")
        yield* client["learning.remove"]({ id: two.id })
        // HE-135: one of no project, its profile's alone: listed for the profile, not the project.
        const alone = yield* client["learning.create"]({ subject: { profile_id: me.id, name: "Rocket engines" } })
        assert.deepStrictEqual([alone.project_id, alone.profile_id, alone.task_id !== null], [null, me.id, true])
        assert.deepStrictEqual(
          (yield* client["learning.subjects"]({ profile_id: me.id })).map((x) => [x.name, x.project_id]),
          [
            ["The language", project.id],
            ["Rocket engines", null],
          ],
        )
        assert.strictEqual((yield* client["learning.subjects"]({ project_id: project.id })).length, 1)
        const again = yield* client["learning.create"]({ subject: { profile_id: me.id, name: "rocket engines" } }).pipe(Effect.flip)
        assert.deepStrictEqual(again._tag === "Conflict" ? again.reason : again._tag, "duplicate_name")
        assert.strictEqual((yield* client["learning.create"]({ subject: { name: "No one's" } }).pipe(Effect.flip))._tag, "Invalid")
        const noProfile = yield* client["learning.create"]({ subject: { profile_id: ProfileId.make("nope"), name: "X" } }).pipe(Effect.flip)
        assert.deepStrictEqual(noProfile._tag === "NotFound" ? noProfile.what : noProfile._tag, "profile")
        yield* client["learning.remove"]({ id: alone.id })
        // Removed, with its thread.
        yield* client["learning.remove"]({ id: s.id })
        assert.deepStrictEqual(yield* client["learning.subjects"]({ project_id: project.id }), [])
        assert.isNull(yield* (yield* TaskRepo).get(s.task_id ?? assert.fail("no thread")))
        assert.strictEqual((yield* client["learning.remove"]({ id: s.id }).pipe(Effect.flip))._tag, "NotFound")
      }),
    ),
  )
})
