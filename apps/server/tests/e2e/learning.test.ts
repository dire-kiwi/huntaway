import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option, Schema, Stream } from "effect"
import { RpcClient } from "effect/rpc"
import { QUIZ_DONT_KNOW, QUIZ_HINT, TaskChanged } from "@huntaway/contracts"
import type { LearningSubjectDetail, SubjectId } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE, gitRepo } from "@huntaway/testing"
import { CliRpcs, httpRpcClientLayer } from "../../src/cli/rpc.ts"
import { socketRpcClientLayer, startServer } from "./launch.ts"

// Learning on a whole server (HE-128): two subjects of one project, each in its own thread run by the fake claude's
// quiz (its `fake-quiz` scope, packages/testing/bin/fake-quiz.ts) through the board's learning tools. One goes from
// `learning.create` to known, each question answered on its card (`threads.answerQuestion`) as the web answers it; the
// other is asked and answered once, and is left as it was by everything the first went through.

const isTask = Schema.is(TaskChanged)

/** A subject's open question, asked on a card, with `n` questions asked. */
const asked = (n: number) => (d: LearningSubjectDetail) =>
  d.questions.length === n && d.questions.at(-1)?.mark === null && d.questions.at(-1)?.request_id !== null
const shim = ensureShim()

describe.skipIf(shim === null)("learning on a whole server", () => {
  it.live("a subject goes from new to known through its question cards; a second subject of the project isn't touched", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const repo = yield* gitRepo
      const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
      const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
      const claudeHome = `${dataDir}/claude-home`
      yield* fs.makeDirectory(claudeHome, { recursive: true })
      const claude = yield* http["configs.create"]({ config: { name: "Claude", agent: "claude", config_dir: claudeHome } })
      const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [claude.id] } })
      yield* http["host.updateSettings"]({ patch: { experiments: ["learning"] } })
      const project = yield* http["projects.create"]({ project: { profile_id: profile.id, name: "Roadbook", repo_path: repo } })

      const { language, runs } = yield* Effect.gen(function* () {
        const socket = yield* RpcClient.make(CliRpcs)
        const detail = (id: SubjectId) => http["learning.subject"]({ id })
        /**
         * The subject as it is once its thread's agent has done `holds`: read again on each event of the thread's task
         * that says its run is over. Started before what it waits for.
         */
        const until = (name: string, holds: (d: LearningSubjectDetail) => boolean) =>
          socket["board.watch"]({}).pipe(
            Stream.filter((m) => isTask(m) && m.task.task_type === "learning" && m.task.title === name && !m.task.running),
            Stream.mapEffect(() =>
              Effect.flatMap(http["learning.subjects"]({ project_id: project.id }), (all) => {
                const s = all.find((x) => x.name === name)
                return s === undefined ? Effect.succeed(null) : detail(s.id)
              }),
            ),
            Stream.filter((d): d is LearningSubjectDetail => d !== null && holds(d)),
            Stream.take(1),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
            Effect.forkChild({ startImmediately: true }),
          )
        /** Answers its open question on its card, and waits for `holds`. */
        const answer = (d: LearningSubjectDetail, given: string | { readonly choices: ReadonlyArray<string> }, holds: (d: LearningSubjectDetail) => boolean) =>
          Effect.gen(function* () {
            const open = d.questions.at(-1)
            const thread = d.subject.task_id
            if (open?.request_id === null || open === undefined || thread === null) return assert.fail("no open question")
            const next = yield* until(d.subject.name, holds)
            yield* http["threads.answerQuestion"]({ task_id: thread, request_id: open.request_id, ...(typeof given === "string" ? { text: given } : given) })
            return yield* Fiber.join(next)
          })

        // Two subjects: each thread starts on its own, registers its objectives and asks its first question.
        const first = yield* until("The language", asked(1))
        const second = yield* until("How a chart runs", asked(1))
        yield* http["learning.create"]({ subject: { project_id: project.id, name: "The language", scope: "fake-quiz" } })
        yield* http["learning.create"]({ subject: { project_id: project.id, name: "How a chart runs", scope: "fake-quiz" } })
        let lang = yield* Fiber.join(first)
        let chart = yield* Fiber.join(second)
        assert.deepStrictEqual(
          lang.objectives.map((o) => [o.number, o.level]),
          [
            [1, "new"],
            [2, "new"],
          ],
        )
        // A client doesn't get the answer key of an open question: not in the record, nor in the thread's tool calls.
        assert.strictEqual(lang.questions[0]?.expected, null)
        const page = yield* socket["threads.watch"]({ task_id: lang.subject.task_id ?? assert.fail("no thread"), limit: 200 }).pipe(
          Stream.take(1),
          Stream.runCollect,
        )
        const shown = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(page)
        assert.include(shown, "quiz_ask")
        assert.notInclude(shown, "answer for O1")

        // The second: a hint, which its agent gives with the card opened again, after the user's message.
        const card = chart.questions[0]?.request_id
        chart = yield* answer(chart, { choices: [QUIZ_HINT] }, (d) => d.questions[0]?.request_id !== card && d.questions[0]?.mark === null)
        assert.isTrue(chart.questions[0]?.hinted)
        // Then "I don't know", on the card opened again: marked wrong, and its next question asked.
        chart = yield* answer(chart, { choices: [QUIZ_DONT_KNOW] }, asked(2))
        assert.deepStrictEqual(
          [chart.questions[0]?.answer, chart.questions[0]?.mark, chart.subject.levels],
          ["I don't know", "wrong", { new: 1, shaky: 1, solid: 0 }],
        )

        // The first: four questions make its two objectives solid, a fifth is the final task, and it's known.
        for (let n = 2; n <= 5; n++) lang = yield* answer(lang, `fake answer ${n - 1}`, asked(n))
        assert.deepStrictEqual(
          lang.objectives.map((o) => o.level),
          ["solid", "solid"],
        )
        assert.isTrue(lang.questions.at(-1)?.final)
        lang = yield* answer(lang, "fake final answer", (d) => d.subject.status === "known")
        return { language: lang, runs: yield* detail(chart.subject.id) }
      }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)), Effect.timeout("120 seconds"))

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
      // The other subject is where it was left: its own two questions, the second open, still being learnt.
      assert.deepStrictEqual(
        [runs.subject.status, runs.known, runs.questions.length, runs.questions[1]?.mark, runs.subject.levels],
        ["learning", false, 2, null, { new: 1, shaky: 1, solid: 0 }],
      )
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  // HE-135: a subject needn't be of a project. Its thread is in none (`S-1`), and its agent runs there as any learning
  // thread's does: in its own folder, with the learning tools.
  it.live("a subject of no project is learnt in a thread in no project", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
      const http = yield* RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
      const claudeHome = `${dataDir}/claude-home`
      yield* fs.makeDirectory(claudeHome, { recursive: true })
      const claude = yield* http["configs.create"]({ config: { name: "Claude", agent: "claude", config_dir: claudeHome } })
      const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [claude.id] } })
      yield* http["host.updateSettings"]({ patch: { experiments: ["learning"] } })

      const rockets = yield* Effect.gen(function* () {
        const socket = yield* RpcClient.make(CliRpcs)
        /** The profile's one subject once its thread's run is over and `holds`. Started before what it waits for. */
        const until = (holds: (d: LearningSubjectDetail) => boolean) =>
          socket["board.watch"]({}).pipe(
            Stream.filter((m) => isTask(m) && m.task.task_type === "learning" && m.task.project_id === null && !m.task.running),
            Stream.mapEffect(() =>
              Effect.flatMap(http["learning.subjects"]({ profile_id: profile.id }), (all) =>
                all[0] === undefined ? Effect.succeed(null) : http["learning.subject"]({ id: all[0].id }),
              ),
            ),
            Stream.filter((d): d is LearningSubjectDetail => d !== null && holds(d)),
            Stream.take(1),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
            Effect.forkChild({ startImmediately: true }),
          )
        const first = yield* until(asked(1))
        const made = yield* http["learning.create"]({ subject: { profile_id: profile.id, name: "Rocket engines", scope: "fake-quiz" } })
        assert.deepStrictEqual([made.project_id, made.profile_id], [null, profile.id])
        const one = yield* Fiber.join(first)
        const thread = one.subject.task_id ?? assert.fail("no thread")
        const task = yield* http["tasks.get"]({ id: thread })
        assert.deepStrictEqual([task.key, task.project_id, task.task_type, task.status], ["S-1", null, "learning", "needs_attention"])
        // Its first question, answered on its card: marked, and the next one asked.
        const open = one.questions[0]?.request_id ?? assert.fail("no card")
        const next = yield* until(asked(2))
        yield* http["threads.answerQuestion"]({ task_id: thread, request_id: open, text: "fake answer 1" })
        return yield* Fiber.join(next)
      }).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)), Effect.timeout("120 seconds"))

      assert.deepStrictEqual(
        [rockets.subject.name, rockets.subject.project_id, rockets.questions[0]?.mark, rockets.questions[0]?.answer, rockets.subject.levels],
        ["Rocket engines", null, "correct", "fake answer 1", { new: 1, shaky: 1, solid: 0 }],
      )
      // It's the profile's, and no project's.
      assert.strictEqual((yield* http["learning.subjects"]({ profile_id: profile.id })).length, 1)
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
