import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, Schema, Stream } from "effect"
import { QUIZ_DONT_KNOW, QUIZ_HINT } from "@huntaway/contracts"
import type { LearningSubjectDetail } from "@huntaway/contracts"
import { ensureShim, gitRepo } from "@huntaway/testing"
import { itLive, setupLearning, untilLearning, withSocket } from "./helpers.ts"

const asked = (n: number) => (d: LearningSubjectDetail | null) =>
  d !== null && d.questions.length === n && d.questions.at(-1)?.mark === null && d.questions.at(-1)?.request_id !== null
const shim = ensureShim()

describe.skipIf(shim === null)("learning on a whole server", () => {
  itLive(
    "a subject goes from new to known through its question cards; a second subject of the project isn't touched",
    Effect.gen(function* () {
      const [repo, { port, token, http, profile }] = [yield* gitRepo, yield* setupLearning]
      const project = yield* http["projects.create"]({ project: { profile_id: profile.id, name: "Roadbook", repo_path: repo } })

      const { language, runs } = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const readByName = (name: string) =>
            Effect.flatMap(http["learning.subjects"]({ project_id: project.id }), (all) => {
              const s = all.find((x) => x.name === name)
              return s === undefined ? Effect.succeed(null) : http["learning.subject"]({ id: s.id })
            })
          const until = (name: string, holds: (d: LearningSubjectDetail | null) => boolean) =>
            untilLearning(socket, (t) => t.title === name, readByName(name), holds)
          const answer = (
            d: LearningSubjectDetail,
            given: string | { readonly choices: ReadonlyArray<string> },
            holds: (d: LearningSubjectDetail | null) => boolean,
          ) =>
            Effect.gen(function* () {
              const [open, thread] = [d.questions.at(-1), d.subject.task_id]
              if (open?.request_id === null || open === undefined || thread === null) return assert.fail("no open question")
              const next = yield* until(d.subject.name, holds)
              yield* http["threads.answerQuestion"]({ task_id: thread, request_id: open.request_id, ...(typeof given === "string" ? { text: given } : given) })
              return (yield* Fiber.join(next)) ?? assert.fail("no subject")
            })

          const [first, second] = [yield* until("The language", asked(1)), yield* until("How a chart runs", asked(1))]
          yield* http["learning.create"]({ subject: { project_id: project.id, name: "The language", scope: "fake-quiz" } })
          yield* http["learning.create"]({ subject: { project_id: project.id, name: "How a chart runs", scope: "fake-quiz" } })
          let lang = (yield* Fiber.join(first)) ?? assert.fail("no lang")
          let chart = (yield* Fiber.join(second)) ?? assert.fail("no chart")
          assert.deepStrictEqual(
            lang.objectives.map((o) => [o.number, o.level]),
            [
              [1, "new"],
              [2, "new"],
            ],
          )
          assert.strictEqual(lang.questions[0]?.expected, null)
          const page = yield* socket["threads.watch"]({ task_id: lang.subject.task_id ?? assert.fail("no thread"), limit: 200 }).pipe(
            Stream.take(1),
            Stream.runCollect,
          )
          const shown = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(page)
          assert.include(shown, "quiz_ask")
          assert.notInclude(shown, "answer for O1")

          const card = chart.questions[0]?.request_id
          chart = yield* answer(chart, { choices: [QUIZ_HINT] }, (d) => d !== null && d.questions[0]?.request_id !== card && d.questions[0]?.mark === null)
          assert.isTrue(chart.questions[0]?.hinted)
          chart = yield* answer(chart, { choices: [QUIZ_DONT_KNOW] }, asked(2))
          assert.deepStrictEqual(
            [chart.questions[0]?.answer, chart.questions[0]?.mark, chart.subject.levels],
            ["I don't know", "wrong", { new: 1, shaky: 1, solid: 0 }],
          )

          for (let n = 2; n <= 5; n++) lang = yield* answer(lang, `fake answer ${n - 1}`, asked(n))
          assert.deepStrictEqual(
            lang.objectives.map((o) => o.level),
            ["solid", "solid"],
          )
          assert.isTrue(lang.questions.at(-1)?.final)
          lang = yield* answer(lang, "fake final answer", (d) => d?.subject.status === "known")
          return { language: lang, runs: yield* http["learning.subject"]({ id: chart.subject.id }) }
        }),
      ).pipe(Effect.timeout("120 seconds"))

      assert.deepStrictEqual(
        [language.known, language.subject.status, language.subject.summary, language.questions.length, language.final],
        [true, "known", "fake-quiz: the user knows the subject", 5, language.questions[4]?.id],
      )
      assert.deepStrictEqual(
        language.questions.map((q) => [q.kind, q.mark, q.answer, q.expected !== null]),
        [
          ["predict", "correct", "fake answer 1", true],
          ["write", "correct", "fake answer 2", true],
          ["pick", "correct", "fake answer 3", true],
          ["read", "correct", "fake answer 4", true],
          ["write", "correct", "fake final answer", true],
        ],
      )
      assert.deepStrictEqual(
        [runs.subject.status, runs.known, runs.questions.length, runs.questions[1]?.mark, runs.subject.levels],
        ["learning", false, 2, null, { new: 1, shaky: 1, solid: 0 }],
      )
    }),
  )

  itLive(
    "a subject of no project is learnt in a thread in no project",
    Effect.gen(function* () {
      const { port, token, http, profile } = yield* setupLearning
      const rockets = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const read = Effect.flatMap(http["learning.subjects"]({ profile_id: profile.id }), (all) =>
            all[0] === undefined ? Effect.succeed(null) : http["learning.subject"]({ id: all[0].id }),
          )
          const until = (holds: (d: LearningSubjectDetail | null) => boolean) => untilLearning(socket, (t) => t.project_id === null, read, holds)
          const first = yield* until(asked(1))
          const made = yield* http["learning.create"]({ subject: { profile_id: profile.id, name: "Rocket engines", scope: "fake-quiz" } })
          assert.deepStrictEqual([made.project_id, made.profile_id], [null, profile.id])
          const one = (yield* Fiber.join(first)) ?? assert.fail("no subject")
          const thread = one.subject.task_id ?? assert.fail("no thread")
          const task = yield* http["tasks.get"]({ id: thread })
          assert.deepStrictEqual([task.key, task.project_id, task.task_type, task.status], ["S-1", null, "learning", "needs_attention"])
          const next = yield* until(asked(2))
          yield* http["threads.answerQuestion"]({ task_id: thread, request_id: one.questions[0]?.request_id ?? assert.fail("no card"), text: "fake answer 1" })
          return (yield* Fiber.join(next)) ?? assert.fail("no subject")
        }),
      ).pipe(Effect.timeout("120 seconds"))

      assert.deepStrictEqual(
        [rockets.subject.name, rockets.subject.project_id, rockets.questions[0]?.mark, rockets.questions[0]?.answer, rockets.subject.levels],
        ["Rocket engines", null, "correct", "fake answer 1", { new: 1, shaky: 1, solid: 0 }],
      )
      assert.strictEqual((yield* http["learning.subjects"]({ profile_id: profile.id })).length, 1)
    }),
  )
})
