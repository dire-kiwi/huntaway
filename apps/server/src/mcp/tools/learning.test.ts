import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema, Stream } from "effect"
import type { Layer, Scope } from "effect"
import { QUIZ_DONT_KNOW, QUIZ_HINT, quizCardOf, ThreadSnapshot } from "@huntaway/contracts"
import type { LearningSubject, QuestionRequest, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestMcp } from "@huntaway/testing"
import { Learning } from "../../learning/Learning.ts"
import { LearningRepo } from "../../learning/LearningRepo.ts"
import { NOT_A_LEARNING_THREAD } from "../../learning/Quiz.ts"
import { Questions } from "../../permissions/Questions.ts"
import { Actor } from "../../platform/Changes.ts"
import { toJson } from "../../platform/columns.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { RunInput } from "../../runs/RunInput.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import { QUIZ_ASKED, QUIZ_HINTED, QUIZ_PREPARED } from "./learning.ts"
import { agentOn, at, bound, deep, eq, inc, pick, task } from "./tests/board.ts"

const isSnapshot = Schema.is(ThreadSnapshot)
const switchOn = Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })).pipe(Effect.orDie)
const threadOf = (s: LearningSubject): TaskId => s.task_id ?? assert.fail("the subject has no thread")

const setup = Effect.gen(function* () {
  yield* switchOn
  const owner = yield* (yield* Profiles).create({ name: "me" }).pipe(Effect.orDie)
  const project = yield* (yield* Projects).create({ profile_id: owner.id, name: "Roadbook", key: "RB", repo_path: yield* gitRepo }).pipe(Effect.orDie)
  const subject = yield* (yield* Learning).create({ project_id: project.id, name: "The language", scope: "Read and write charts" }).pipe(Effect.orDie)
  const thread = threadOf(subject)
  const agent = yield* fakeAgent({ task: thread })
  return { owner, project, subject, thread, agent, me: bound(agent) }
})
type McpEnv = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
type LearnCtx = Effect.Success<typeof setup>
const tLearn = <E>(name: string, fn: (ctx: LearnCtx) => Effect.Effect<void, E, McpEnv>) =>
  it.effect(name, () => Effect.flatMap(setup, fn).pipe(Effect.scoped, Effect.provide(TestMcp())))

const cards = (thread: TaskId) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(thread)),
    (s) => s.requests.flatMap((r): ReadonlyArray<QuestionRequest> => (r.type === "question" ? [r] : [])),
  ).pipe(Effect.orDie)
const lastCard = (thread: TaskId) => Effect.map(cards(thread), (all) => all.at(-1) ?? assert.fail("no card"))
const sentTexts = (t: Task) => [...t.steering.map((m) => m.text), ...(t.queued_message === null ? [] : [t.queued_message])]

const Objectives = Schema.Array(Schema.Struct({ id: Schema.String, level: Schema.String, text: Schema.optional(Schema.String) }))
const objectivesOf = (v: unknown) => {
  const found = at(v, "objectives")
  return Schema.is(Objectives)(found) ? found : assert.fail("no objectives")
}
const levelOf = (v: unknown, id: string) => objectivesOf(v).find((o) => o.id === id)?.level

const TWO = {
  objectives: [
    { id: "O1", text: "Say which state a chart ends in", kinds: ["pick", "predict"], refs: ["spec/execution.md"], check: "roadbook run" },
    { text: "Write a machine that passes roadbook check", kinds: ["read", "write"] },
  ],
}
const ask = (kind: string, objectives: ReadonlyArray<string>, extra: Readonly<Record<string, unknown>> = {}) => ({
  objectives,
  kind,
  prompt: `A ${kind} question`,
  expected: `The ${kind} answer`,
  ...(kind === "pick" ? { options: ["A", "B", "C"] } : {}),
  ...extra,
})
const addedTool = (
  id: string,
  name: string,
  input: Readonly<Record<string, unknown>>,
  extra: { parent_id?: string; kind?: "mcp" | "read" | "subagent"; server?: string } = {},
) => ({
  type: "item.added" as const,
  item: {
    id,
    type: "tool_call" as const,
    name,
    kind: extra.kind ?? "mcp",
    status: "running" as const,
    input,
    ...(extra.server === undefined ? {} : { server: extra.server }),
    ...(extra.parent_id === undefined ? {} : { parent_id: extra.parent_id }),
  },
})
const snapshotItems = (thread: TaskId) =>
  Effect.gen(function* () {
    const [first] = yield* (yield* Threads).watch(thread, { limit: 50 }).pipe(Stream.take(1), Stream.runCollect, Effect.orDie)
    return isSnapshot(first) ? first.items : assert.fail("no snapshot")
  })

describe("the learning tools", () => {
  tLearn(
    "refuse while the experiment is off, and outside a learning thread; thread redacts answer keys",
    Effect.fnUntraced(function* ({ project, thread, me }) {
      const ordinary = bound(yield* agentOn(yield* task(project, "Write the guide")))
      for (const [tool, args] of [
        ["learning_get", {}],
        ["quiz_mark", { mark: "correct" }],
        ["learning_finish", {}],
        ["quiz_ask", ask("read", ["O1"])],
      ] as const) {
        eq(yield* ordinary.err(tool, args), NOT_A_LEARNING_THREAD(tool))
      }
      inc(yield* ordinary.err("learning_set", TWO), "needs the subject")

      const threads = yield* Threads
      const text = yield* toJson({
        subject: { name: "The language" },
        questions: [{ id: "Q1", prompt: "Which?", expected: "The key", check: "roadbook run" }],
        open: "Q1",
      })
      yield* threads
        .appendFromAgent(thread, [
          addedTool("toolu_ask", "quiz_ask", { kind: "pick", prompt: "Which?", expected: "The key", check: "roadbook run" }, { server: "huntaway" }),
          addedTool("toolu_get", "learning_get", {}, { server: "huntaway" }),
          addedTool("toolu_other", "Read", { expected: "kept" }, { kind: "read" }),
        ])
        .pipe(Effect.orDie)
      yield* threads
        .appendFromAgent(thread, [
          { type: "item.updated", item_id: "toolu_get", patch: { status: "completed", result: { content: text } } },
          { type: "item.updated", item_id: "toolu_ask", patch: { input: { prompt: "Which?", expected: "The key" }, status: "completed" } },
        ])
        .pipe(Effect.orDie)
      const items = yield* snapshotItems(thread)
      const shown = yield* toJson(items)
      assert.notInclude(shown, "The key")
      assert.notInclude(shown, "roadbook run")
      inc(shown, "kept", "another tool's input is as it was")
      const get = items.find((i) => i.id === "toolu_get")
      inc(get?.type === "tool_call" ? (get.result?.content ?? "") : "", '"prompt":"Which?"')

      yield* Effect.flatMap(HostSettings, (s) => s.update({ experiments: [] })).pipe(Effect.orDie)
      inc(yield* me.err("learning_get", {}), "experiment")
      inc(yield* ordinary.err("learning_set", { ...TWO, subject: "The language" }), "experiment")
    }),
  )

  tLearn(
    "learning_set registers objectives from its thread, project tasks by name, and numbers new ids after explicit ones",
    Effect.fnUntraced(function* ({ owner, project, subject, me }) {
      const set = yield* me.ok("learning_set", { ...TWO, guide: "learning-roadbook-language", commit: "abc1234" })
      deep(pick(set, "added", "updated", "guide", "commit"), [["O1", "O2"], [], "learning-roadbook-language", "abc1234"])
      deep(
        objectivesOf(set).map((o) => [o.id, o.level]),
        [
          ["O1", "new"],
          ["O2", "new"],
        ],
      )

      const ordinary = bound(yield* agentOn(yield* task(project, "Write the guide")))
      const again = yield* ordinary.ok("learning_set", {
        subject: "the LANGUAGE",
        objectives: [
          { id: "O2", core: false },
          { id: "o5", text: "Find where a compile error goes", kinds: ["find", "explain"] },
        ],
      })
      deep(pick(again, "added", "updated"), [["O5"], ["O2"]])
      const stored = yield* (yield* LearningRepo).objectives([subject.id])
      deep(
        stored.map((o) => [o.number, o.text, o.core, o.kinds, o.check]),
        [
          [1, "Say which state a chart ends in", true, ["pick", "predict"], "roadbook run"],
          [2, "Write a machine that passes roadbook check", false, ["read", "write"], null],
          [5, "Find where a compile error goes", true, ["find", "explain"], null],
        ],
      )
      deep(
        pick(
          yield* ordinary.ok("learning_set", { subject: "The language", objectives: [{ text: "Explain the hash" }, { id: "O1", retired: true }] }),
          "added",
          "updated",
        ),
        [["O6"], ["O1"]],
      )

      for (const [args, why] of [
        [{ subject: "Charts", objectives: [] }, 'no subject named "Charts"'],
        [{ subject: "The language", objectives: [{ id: "O9" }] }, "needs its text"],
        [{ subject: "The language", objectives: [{ id: "X1", text: "x" }] }, "isn't an objective's id"],
      ] as const)
        inc(yield* ordinary.err("learning_set", args), why)
      const other = yield* (yield* Projects).create({ profile_id: owner.id, name: "Other", key: "OT", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      inc(
        yield* bound(yield* agentOn(yield* task(other, "Elsewhere"))).err("learning_set", { subject: "The language", objectives: [] }),
        'no subject named "The language"',
      )

      const s2 = yield* (yield* Learning).create({ project_id: project.id, name: "Numbering", scope: "s" }).pipe(Effect.orDie)
      const m2 = bound(yield* fakeAgent({ task: threadOf(s2) }))
      deep(pick(yield* m2.ok("learning_set", { objectives: [{ text: "X" }, { id: "O1", text: "Y" }] }), "added", "updated"), [["O1", "O2"], []])
      deep(pick(yield* m2.ok("learning_set", { objectives: [{ text: "A" }, { id: "O3", text: "B" }, { id: "O1", core: false }] }), "added", "updated"), [
        ["O3", "O4"],
        ["O1"],
      ])
      deep(
        (yield* (yield* LearningRepo).objectives([s2.id])).map((o) => [o.number, o.text, o.core]),
        [
          [1, "Y", false],
          [2, "X", true],
          [3, "B", true],
          [4, "A", true],
        ],
      )
    }),
  )

  tLearn(
    "a subject of no project: its thread's tools, and learning_set by name from a task in no project (HE-135)",
    Effect.fnUntraced(function* ({ owner, project, me: inProject }) {
      const alone = yield* (yield* Learning).create({ profile_id: owner.id, name: "Rocket engines" }).pipe(Effect.orDie)
      const thread = bound(yield* fakeAgent({ task: threadOf(alone) }))
      deep([at(yield* thread.ok("learning_get", {}), "subject", "project"), at(yield* inProject.ok("learning_get", {}), "subject", "project")], [false, true])

      const set = yield* thread.ok("learning_set", {
        guide: "learning-rocket-engines",
        objectives: [{ text: "Say which cycle an engine uses", kinds: ["pick", "explain"], refs: ["https://example.org/cycles"] }],
      })
      deep(pick(set, "added", "guide", "commit"), [["O1"], "learning-rocket-engines", null])
      eq((yield* thread.ok("quiz_ask", ask("pick", ["O1"])))["question"], "Q1")
      eq(levelOf(yield* thread.ok("quiz_mark", { mark: "correct", answer: "A" }), "O1"), "shaky")

      const tasks = yield* Tasks
      const outside = bound(
        yield* agentOn(yield* tasks.create({ profile_id: owner.id, task_type: "scratch", title: "Write the guide", description: "" }, Actor.user)),
      )
      deep((yield* outside.ok("learning_set", { subject: "ROCKET engines", objectives: [{ text: "Size a pump", kinds: ["predict", "read"] }] }))["added"], [
        "O2",
      ])
      const missing = yield* outside.err("learning_set", { subject: "The language", objectives: [] })
      inc(missing, 'The profile has no subject of no project named "The language" (it has "Rocket engines")')
      inc(missing, "the profile's Learn page")
      inc(
        yield* bound(yield* agentOn(yield* task(project, "Elsewhere"))).err("learning_set", { subject: "Rocket engines", objectives: [] }),
        'The project has no subject named "Rocket engines"',
      )

      const other = yield* (yield* Profiles).create({ name: "other" }).pipe(Effect.orDie)
      const theirs = bound(yield* agentOn(yield* tasks.create({ profile_id: other.id, task_type: "scratch", title: "Theirs", description: "" }, Actor.user)))
      inc(yield* theirs.err("learning_set", { subject: "Rocket engines", objectives: [] }), "has no subject of no project named")
    }),
  )

  tLearn(
    "quiz_ask records the question and opens its card; hint, answer, code, and multi-line flow",
    Effect.fnUntraced(function* ({ subject, thread, agent, me }) {
      const [repo, questions] = [yield* LearningRepo, yield* Questions]
      yield* me.ok("learning_set", TWO)
      deep(yield* me.ok("quiz_ask", ask("pick", ["O1"], { prompt: "Which state?\n\nIt has two.", commit: "def5678" })), {
        ok: true,
        question: "Q1",
        note: QUIZ_ASKED,
      })
      eq((yield* agent.row).attention, "Q1 · pick: Which state?")
      const card = yield* lastCard(thread)
      deep(
        card.questions[0].options?.map((o) => o.label),
        ["A", "B", "C", QUIZ_HINT, QUIZ_DONT_KNOW],
      )
      eq(card.questions[0].question, "Which state?\n\nIt has two.")
      const quiz = quizCardOf(card) ?? assert.fail("not a quiz card")
      deep([quiz.number, quiz.kind, quiz.objectives, quiz.final, quiz.options], [1, "pick", ["O1"], false, ["A", "B", "C"]])
      assert.notInclude(yield* toJson(card), "The pick answer", "the answer key isn't on the card")
      const [q] = yield* repo.questions([subject.id])
      deep([q?.expected, q?.commit, q?.request_id], ["The pick answer", "def5678", card.id])
      const detail = yield* (yield* Learning).subject(subject.id)
      deep([detail.questions[0]?.expected, detail.questions[0]?.prompt], [null, "Which state?\n\nIt has two."])
      inc(yield* me.err("quiz_ask", ask("read", ["O2"])), "Q1 is still open")

      const hinting = yield* questions.answer(thread, card.id, { choices: [QUIZ_HINT] }).pipe(Effect.orDie)
      const steer = hinting.steering.at(-1) ?? assert.fail("the hint wasn't steered")
      deep([steer.text, (yield* repo.question(quiz.question_id))?.hinted], ["Q1: a hint, please.", true])
      assert.isDefined((yield* lastCard(thread)).resolution)
      inc(yield* me.err("quiz_hint", { hint: " " }), "needs the hint")

      assert.isTrue(yield* (yield* RunInput).steered(yield* agent.row, steer.id))
      assert.isNull((yield* agent.row).attention)
      deep(yield* me.ok("quiz_hint", { hint: "Look at the timer" }), { ok: true, question: "Q1", note: QUIZ_HINTED })
      eq((yield* agent.row).attention, "Q1 · pick: Which state?")
      const again = yield* lastCard(thread)
      assert.notStrictEqual(again.id, card.id)
      assert.isUndefined(again.resolution)
      deep([quizCardOf(again)?.question_id, quizCardOf(again)?.hint], [quiz.question_id, "Look at the timer"])
      eq(again.questions[0].question, "Which state?\n\nIt has two.\n\n**Hint:** Look at the timer")
      eq((yield* repo.question(quiz.question_id))?.request_id, again.id)

      eq(sentTexts(yield* questions.answer(thread, again.id, { choices: ["B"] }).pipe(Effect.orDie)).at(-1), "Q1, my answer: B")
      const ans = yield* repo.question(quiz.question_id)
      deep([ans?.answer, ans?.answered_at !== null, ans?.mark, ans?.hinted], ["B", true, null, true])
      inc(yield* me.err("quiz_hint", { hint: "Another" }), "answered already")

      const marked = yield* me.ok("quiz_mark", { mark: "correct", feedback: "Right: `spec/execution.md:40`" })
      deep([marked["question"], levelOf(marked, "O1"), at(marked, "moved")], ["Q1", "shaky", [{ id: "O1", was: "new", is: "shaky" }]])
      eq((yield* (yield* Learning).subject(subject.id)).questions[0]?.expected, "The pick answer")

      yield* me.ok("quiz_ask", ask("write", ["O2"], { starter: "machine Door {}", language: "roadbook", check: "roadbook check" }))
      const code = yield* lastCard(thread)
      deep(
        code.questions[0].options?.map((o) => o.label),
        [QUIZ_HINT, QUIZ_DONT_KNOW],
      )
      deep([quizCardOf(code)?.starter, quizCardOf(code)?.language], ["machine Door {}", "roadbook"])
      eq(sentTexts(yield* questions.answer(thread, code.id, { choices: [QUIZ_DONT_KNOW] }).pipe(Effect.orDie)).at(-1), "Q2: I don't know.")
      yield* me.ok("quiz_mark", { mark: "wrong", feedback: "Here is how" })
      const [, q2] = yield* repo.questions([subject.id])
      deep([q2?.answer, q2?.mark, q2?.check], [QUIZ_DONT_KNOW, "wrong", "roadbook check"])

      yield* me.ok("quiz_ask", ask("predict", ["O1"]))
      eq(
        sentTexts(yield* questions.answer(thread, (yield* lastCard(thread)).id, { text: "Checkout\nattempts = 4" }).pipe(Effect.orDie)).at(-1),
        "Q3, my answer:\n\nCheckout\nattempts = 4",
      )
    }),
  )

  tLearn(
    "quiz_prepare keeps a builder's question with its answer for the thread to ask by its id, hidden from clients",
    Effect.fnUntraced(function* ({ project, subject, thread, agent, me }) {
      const repo = yield* LearningRepo
      yield* me.ok("learning_set", TWO)
      const KEY = "State B, by spec/execution.md:40"
      deep(yield* me.ok("quiz_prepare", ask("pick", ["O1"], { prompt: "Which state?\n\nIt has two.", expected: KEY, check: "roadbook run a.road" })), {
        ok: true,
        prepared: "P1",
        note: QUIZ_PREPARED,
      })
      eq((yield* me.ok("quiz_prepare", ask("write", ["O2"], { starter: "fn main() {}", language: "rust" })))["prepared"], "P2")
      deep([(yield* repo.questions([subject.id])).length, (yield* cards(thread)).length, (yield* agent.row).attention], [0, 0, null])

      const before = yield* me.ok("learning_get", {})
      deep(at(before, "prepared"), [
        { id: "P1", objectives: ["O1"], kind: "pick", final: false, prompt: "Which state?" },
        { id: "P2", objectives: ["O2"], kind: "write", final: false, prompt: "A write question" },
      ])
      assert.notInclude(yield* toJson(before), KEY)

      inc(yield* me.err("quiz_ask", { prepared: "P1", prompt: "Another?" }), "takes nothing else")
      inc(yield* me.err("quiz_ask", { prepared: "P9" }), "no prepared question P9 (not asked yet: P1, P2)")
      deep(yield* me.ok("quiz_ask", { prepared: "P1" }), { ok: true, question: "Q1", note: QUIZ_ASKED })
      eq((yield* agent.row).attention, "Q1 · pick: Which state?")
      const card = yield* lastCard(thread)
      const quiz = quizCardOf(card) ?? assert.fail("not a quiz card")
      deep([card.questions[0].question, quiz.kind, quiz.objectives, quiz.options], ["Which state?\n\nIt has two.", "pick", ["O1"], ["A", "B", "C"]])
      const [q] = yield* repo.questions([subject.id])
      deep([q?.expected, q?.check, q?.request_id], [KEY, "roadbook run a.road", card.id])

      const asked = yield* me.ok("learning_get", {})
      const record = at(asked, "questions")
      deep([Array.isArray(record) ? at(record[0], "expected") : null, at(asked, "open")], [KEY, "Q1"])
      deep(at(asked, "prepared"), [{ id: "P2", objectives: ["O2"], kind: "write", final: false, prompt: "A write question" }])
      assert.isNull((yield* (yield* Learning).subject(subject.id)).questions[0]?.expected)
      assert.notInclude(yield* toJson(card), KEY)

      inc(yield* me.err("quiz_ask", { prepared: "P2" }), "Q1 is still open")
      yield* me.ok("quiz_mark", { mark: "correct" })
      inc(yield* me.err("quiz_ask", { prepared: "P1" }), "P1 was asked already, as Q1")
      yield* me.ok("learning_set", { objectives: [{ id: "O2", retired: true }] })
      for (const [tool, args, why] of [
        ["quiz_ask", { prepared: "P2" }, "P2 tests O2, retired since it was prepared"],
        ["quiz_prepare", ask("read", ["O2"]), "O2 is retired"],
        ["quiz_prepare", { ...ask("pick", ["O1"]), options: ["A"] }, "two at least"],
        ["quiz_prepare", { ...ask("read", ["O1"]), expected: " " }, "quiz_prepare needs expected"],
        ["quiz_ask", { objectives: ["O1"], prompt: "What?", expected: "This" }, "needs the question's kind"],
      ] as const)
        inc(yield* me.err(tool, args), why)
      eq(yield* bound(yield* agentOn(yield* task(project, "Write the guide"))).err("quiz_prepare", ask("read", ["O1"])), NOT_A_LEARNING_THREAD("quiz_prepare"))

      const threads = yield* Threads
      const brief = yield* toJson(asked)
      yield* threads
        .appendFromAgent(thread, [
          addedTool(
            "toolu_builder",
            "Agent",
            { subagent_type: "learning-builder", description: "Prepare a question", prompt: "Prepare a pick question on O1." },
            { kind: "subagent" },
          ),
          addedTool(
            "toolu_prepare",
            "quiz_prepare",
            { objectives: ["O1"], kind: "pick", prompt: "Which state?", options: ["A", "B"], expected: KEY, check: "roadbook run a.road" },
            { parent_id: "toolu_builder", server: "huntaway" },
          ),
          addedTool("toolu_asked", "quiz_ask", { prepared: "P1" }, { server: "huntaway" }),
          addedTool("toolu_read", "learning_get", {}, { server: "huntaway" }),
        ])
        .pipe(Effect.orDie)
      yield* threads
        .appendFromAgent(thread, [
          { type: "item.updated", item_id: "toolu_prepare", patch: { input: { kind: "pick", prompt: "Which state?", expected: KEY }, status: "completed" } },
          { type: "item.updated", item_id: "toolu_prepare", patch: { result: { content: '{"ok":true,"prepared":"P1"}' } } },
          { type: "item.updated", item_id: "toolu_builder", patch: { status: "completed", result: { content: "P1 is prepared: a pick question on O1." } } },
          { type: "item.updated", item_id: "toolu_read", patch: { status: "completed", result: { content: brief } } },
        ])
        .pipe(Effect.orDie)
      const items = yield* snapshotItems(thread)
      const shown = yield* toJson(items)
      assert.notInclude(shown, KEY)
      assert.notInclude(shown, "roadbook run a.road")
      const prepared = items.find((i) => i.id === "toolu_prepare")
      deep(prepared?.type === "tool_call" ? prepared.input : null, { kind: "pick", prompt: "Which state?" })
      inc(shown, "P1 is prepared: a pick question on O1.")
    }),
  )

  tLearn(
    "quiz_ask validates inputs and quiz_mark marks only open or contested questions",
    Effect.fnUntraced(function* ({ subject, thread, me }) {
      const repo = yield* LearningRepo
      yield* me.ok("learning_set", TWO)
      for (const [args, why] of [
        [ask("read", ["O7"]), "has no objective O7"],
        [ask("read", []), "needs the objectives"],
        [{ ...ask("pick", ["O1"]), options: ["A"] }, "two at least"],
        [{ ...ask("pick", ["O1"]), options: ["A", QUIZ_HINT] }, "card's own"],
        [{ ...ask("pick", ["O1"]), options: ["A", "A"] }, "different"],
        [{ ...ask("read", ["O1"]), options: ["A", "B"] }, "Only a Pick question"],
        [{ ...ask("read", ["O1"]), expected: " " }, "needs expected"],
        [{ ...ask("read", ["O1"]), prompt: " " }, "prompt"],
      ] as const)
        inc(yield* me.err("quiz_ask", args), why)
      yield* me.ok("learning_set", { objectives: [{ id: "O1", retired: true }] })
      inc(yield* me.err("quiz_ask", ask("read", ["O1"])), "O1 is retired")
      deep(yield* repo.questions([subject.id]), [])

      inc(yield* me.err("quiz_mark", { mark: "correct" }), "No question is open")
      yield* me.ok("quiz_ask", ask("read", ["O2"]))
      const marked = yield* me.ok("quiz_mark", { mark: "partly", answer: "It loops", feedback: "Half of it" })
      deep([marked["mark"], levelOf(marked, "O2")], ["partly", "shaky"])
      assert.isDefined((yield* lastCard(thread)).resolution)
      const [q] = yield* repo.questions([subject.id])
      deep([q?.answer, q?.mark, q?.feedback], ["It loops", "partly", "Half of it"])

      for (const [args, why] of [
        [{ mark: "correct" }, "No question is open"],
        [{ question: "Q1", mark: "correct" }, "Q1 isn't open: it's marked partly"],
        [{ question: "Q9", mark: "correct" }, "no question Q9"],
        [{ question: "Q1", mark: "correct", expected: "x" }, "contested"],
      ] as const)
        inc(yield* me.err("quiz_mark", args), why)
      yield* me.ok("quiz_mark", { question: "Q1", mark: "correct", contested: true, expected: "It loops back to Idle" })
      const [contested] = yield* repo.questions([subject.id])
      deep([contested?.mark, contested?.expected, contested?.feedback], ["correct", "It loops back to Idle", "Half of it"])
    }),
  )

  tLearn(
    "learning_finish is refused until the rule says known; paused ends the sitting",
    Effect.fnUntraced(function* ({ subject, thread, me }) {
      const repo = yield* LearningRepo
      yield* me.ok("learning_set", TWO)
      inc(yield* me.err("learning_finish", { summary: "Done" }), "Core objectives not solid yet: O1, O2")

      yield* me.ok("quiz_ask", ask("pick", ["O1"]))
      eq((yield* me.ok("learning_finish", { paused: true, summary: "O1 next time" }))["status"], "paused")
      const subPaused = yield* repo.subject(subject.id)
      deep([(yield* repo.questions([subject.id]))[0]?.mark, (yield* lastCard(thread)).resolution?.outcome], ["unanswered", "cancel"])
      deep([subPaused?.status, subPaused?.summary], ["paused", "O1 next time"])

      const answerAndMark = (kind: string, objectives: ReadonlyArray<string>, extra: Readonly<Record<string, unknown>> = {}) =>
        Effect.andThen(me.ok("quiz_ask", ask(kind, objectives, extra)), me.ok("quiz_mark", { mark: "correct", feedback: "Right" }))
      yield* answerAndMark("pick", ["O1"])
      eq((yield* repo.subject(subject.id))?.status, "learning")
      yield* answerAndMark("read", ["O2"])
      yield* answerAndMark("predict", ["O1"])
      const solid = yield* answerAndMark("write", ["O2"])
      deep([levelOf(solid, "O1"), levelOf(solid, "O2"), solid["known"]], ["solid", "solid", false])
      inc(yield* me.err("learning_finish", { summary: "Done" }), "ask the final task")

      eq((yield* answerAndMark("write", [], { final: true }))["known"], true)
      inc(yield* me.err("learning_finish", {}), "needs the summary")
      const known = yield* me.ok("learning_finish", { summary: "Knows the language" })
      const after = yield* repo.subject(subject.id)
      deep([...pick(known, "status", "known"), after?.status, after?.summary, after?.known_at !== null], ["known", true, "known", "Knows the language", true])
      eq((yield* repo.questions([subject.id])).find((q) => q.final)?.objectives.length, 2)
    }),
  )
})
