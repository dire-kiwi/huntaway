import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema, Stream } from "effect"
import { QUIZ_DONT_KNOW, QUIZ_HINT, quizCardOf, ThreadSnapshot } from "@huntaway/contracts"
import type { LearningSubject, QuestionRequest, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestMcp } from "@huntaway/testing"
import { Learning } from "../../learning/Learning.ts"
import { LearningRepo } from "../../learning/LearningRepo.ts"
import { NOT_A_LEARNING_THREAD } from "../../learning/Quiz.ts"
import { Questions } from "../../permissions/Questions.ts"
import { RunInput } from "../../runs/RunInput.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { Actor } from "../../platform/Changes.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import { QUIZ_ASKED, QUIZ_HINTED, QUIZ_PREPARED } from "./learning.ts"
import { agentOn, at, call, err, ok, task } from "./tests/board.ts"

// The board's learning tools (HE-128) through `ToolCalls`, as an agent calls them: what each records, and what each
// refuses (outside a learning thread, while the experiment is off, a finish before the rule is met, a mark for a
// question that isn't open). The card is a board question, answered with `Questions.answer` as the web answers it.

const isSnapshot = Schema.is(ThreadSnapshot)

const switchOn = Effect.flatMap(HostSettings, (s) => s.update({ experiments: ["learning"] })).pipe(Effect.orDie)

/** A profile with a project on a git repository, and a subject of it with its thread. */
const board = Effect.gen(function* () {
  const me = yield* (yield* Profiles).create({ name: "me" })
  const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Roadbook", key: "RB", repo_path: yield* gitRepo })
  const subject = yield* (yield* Learning).create({ project_id: project.id, name: "The language", scope: "Read and write charts" })
  return { me, project, subject }
}).pipe(Effect.orDie)

const threadOf = (s: LearningSubject): TaskId => s.task_id ?? assert.fail("the subject has no thread")

/** The thread's board questions, oldest first. */
const cards = (thread: TaskId) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(thread)),
    (s) => s.requests.flatMap((r): ReadonlyArray<QuestionRequest> => (r.type === "question" ? [r] : [])),
  ).pipe(Effect.orDie)

const lastCard = (thread: TaskId) => Effect.map(cards(thread), (all) => all.at(-1) ?? assert.fail("no card"))

/** What the thread's agent was sent as the user's messages, as the answer that sent the last one says. */
const sentTexts = (t: Task) => [...t.steering.map((m) => m.text), ...(t.queued_message === null ? [] : [t.queued_message])]

const Objectives = Schema.Array(Schema.Struct({ id: Schema.String, level: Schema.String, text: Schema.optional(Schema.String) }))
const isObjectives = Schema.is(Objectives)
const objectivesOf = (v: unknown) => {
  const found = at(v, "objectives")
  return isObjectives(found) ? found : assert.fail("no objectives")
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

describe("the learning tools", () => {
  it.effect("refuse while the experiment is off, and the subject's tools outside a learning thread", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { project, subject } = yield* board
      const ordinary = yield* agentOn(yield* task(project, "Write the guide"))
      for (const tool of ["learning_get", "quiz_mark", "learning_finish"]) {
        assert.strictEqual(err(yield* call(ordinary, tool, tool === "quiz_mark" ? { mark: "correct" } : {})), NOT_A_LEARNING_THREAD(tool))
      }
      assert.strictEqual(err(yield* call(ordinary, "quiz_ask", ask("read", ["O1"]))), NOT_A_LEARNING_THREAD("quiz_ask"))
      // learning_set from an ordinary task needs the subject named.
      assert.include(err(yield* call(ordinary, "learning_set", TWO)), "needs the subject")
      const me = yield* fakeAgent({ task: threadOf(subject) })
      yield* Effect.flatMap(HostSettings, (s) => s.update({ experiments: [] })).pipe(Effect.orDie)
      assert.include(err(yield* call(me, "learning_get", {})), "experiment")
      assert.include(err(yield* call(ordinary, "learning_set", { ...TWO, subject: "The language" })), "experiment")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("learning_set registers objectives from the subject's thread, and from another task of its project by name", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { me, project, subject } = yield* board
      const thread = yield* fakeAgent({ task: threadOf(subject) })
      const set = ok(yield* call(thread, "learning_set", { ...TWO, guide: "learning-roadbook-language", commit: "abc1234" }))
      assert.deepStrictEqual([set["added"], set["updated"], set["guide"], set["commit"]], [["O1", "O2"], [], "learning-roadbook-language", "abc1234"])
      assert.deepStrictEqual(
        objectivesOf(set).map((o) => [o.id, o.level]),
        [
          ["O1", "new"],
          ["O2", "new"],
        ],
      )
      // From an ordinary task of the project, naming it (in any case): O2 changed, O5 added with its id, O3 and O4 left free.
      const ordinary = yield* agentOn(yield* task(project, "Write the guide"))
      const again = ok(
        yield* call(ordinary, "learning_set", {
          subject: "the LANGUAGE",
          objectives: [
            { id: "O2", core: false },
            { id: "o5", text: "Find where a compile error goes", kinds: ["find", "explain"] },
          ],
        }),
      )
      assert.deepStrictEqual([again["added"], again["updated"]], [["O5"], ["O2"]])
      const stored = yield* (yield* LearningRepo).objectives([subject.id])
      assert.deepStrictEqual(
        stored.map((o) => [o.number, o.text, o.core, o.kinds, o.check]),
        [
          [1, "Say which state a chart ends in", true, ["pick", "predict"], "roadbook run"],
          [2, "Write a machine that passes roadbook check", false, ["read", "write"], null],
          [5, "Find where a compile error goes", true, ["find", "explain"], null],
        ],
      )
      // The next one without an id takes the next free number; retiring keeps it.
      const third = ok(
        yield* call(ordinary, "learning_set", { subject: "The language", objectives: [{ text: "Explain the hash" }, { id: "O1", retired: true }] }),
      )
      assert.deepStrictEqual([third["added"], third["updated"]], [["O6"], ["O1"]])
      // What it refuses.
      assert.include(err(yield* call(ordinary, "learning_set", { subject: "Charts", objectives: [] })), 'no subject named "Charts"')
      assert.include(err(yield* call(ordinary, "learning_set", { subject: "The language", objectives: [{ id: "O9" }] })), "needs its text")
      assert.include(err(yield* call(ordinary, "learning_set", { subject: "The language", objectives: [{ id: "X1", text: "x" }] })), "isn't an objective's id")
      // A task in another project doesn't reach it.
      const other = yield* (yield* Projects).create({ profile_id: me.id, name: "Other", key: "OT", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const elsewhere = yield* agentOn(yield* task(other, "Elsewhere"))
      assert.include(err(yield* call(elsewhere, "learning_set", { subject: "The language", objectives: [] })), 'no subject named "The language"')
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("a subject of no project: its thread's tools, and learning_set by name from a task in no project (HE-135)", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { me, project, subject } = yield* board
      const alone = yield* (yield* Learning).create({ profile_id: me.id, name: "Rocket engines" }).pipe(Effect.orDie)
      const thread = yield* fakeAgent({ task: threadOf(alone) })
      // Its record says it has no project; its objectives are registered without a commit.
      assert.deepStrictEqual(at(ok(yield* call(thread, "learning_get", {})), "subject", "project"), false)
      const inProject = yield* fakeAgent({ task: threadOf(subject) })
      assert.deepStrictEqual(at(ok(yield* call(inProject, "learning_get", {})), "subject", "project"), true)
      const set = ok(
        yield* call(thread, "learning_set", {
          guide: "learning-rocket-engines",
          objectives: [{ text: "Say which cycle an engine uses", kinds: ["pick", "explain"], refs: ["https://example.org/cycles"] }],
        }),
      )
      assert.deepStrictEqual([set["added"], set["guide"], set["commit"]], [["O1"], "learning-rocket-engines", null])
      // A question asked and marked, as for a project's.
      const asked = ok(yield* call(thread, "quiz_ask", ask("pick", ["O1"])))
      assert.strictEqual(asked["question"], "Q1")
      assert.strictEqual(levelOf(ok(yield* call(thread, "quiz_mark", { mark: "correct", answer: "A" })), "O1"), "shaky")
      // From a scratch task in no project, by name (in any case); a project's task doesn't reach it, nor it a project's subject.
      const scratch = yield* (yield* Tasks).create({ profile_id: me.id, task_type: "scratch", title: "Write the guide", description: "" }, Actor.user)
      const outside = yield* agentOn(scratch)
      const more = ok(yield* call(outside, "learning_set", { subject: "ROCKET engines", objectives: [{ text: "Size a pump", kinds: ["predict", "read"] }] }))
      assert.deepStrictEqual(more["added"], ["O2"])
      const missing = err(yield* call(outside, "learning_set", { subject: "The language", objectives: [] }))
      assert.include(missing, 'The profile has no subject of no project named "The language" (it has "Rocket engines")')
      assert.include(missing, "the profile's Learn page")
      const ordinary = yield* agentOn(yield* task(project, "Elsewhere"))
      assert.include(
        err(yield* call(ordinary, "learning_set", { subject: "Rocket engines", objectives: [] })),
        'The project has no subject named "Rocket engines"',
      )
      // Another profile's task in no project doesn't reach it either.
      const other = yield* (yield* Profiles).create({ name: "other" }).pipe(Effect.orDie)
      const theirs = yield* agentOn(yield* (yield* Tasks).create({ profile_id: other.id, task_type: "scratch", title: "Theirs", description: "" }, Actor.user))
      assert.include(err(yield* call(theirs, "learning_set", { subject: "Rocket engines", objectives: [] })), "has no subject of no project named")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("learning_set numbers new objectives without ids after the ids it's given, and changes only those there before", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const me = yield* fakeAgent({ task: threadOf(subject) })
      // On an empty subject: the one without an id doesn't take O1, which the next one names.
      const first = ok(yield* call(me, "learning_set", { objectives: [{ text: "X" }, { id: "O1", text: "Y" }] }))
      assert.deepStrictEqual([first["added"], first["updated"]], [["O1", "O2"], []])
      // With O1 and O2 there: "A" doesn't become O3 and then get rewritten by the O3 given after it.
      const second = ok(yield* call(me, "learning_set", { objectives: [{ text: "A" }, { id: "O3", text: "B" }, { id: "O1", core: false }] }))
      assert.deepStrictEqual([second["added"], second["updated"]], [["O3", "O4"], ["O1"]])
      const stored = yield* (yield* LearningRepo).objectives([subject.id])
      assert.deepStrictEqual(
        stored.map((o) => [o.number, o.text, o.core]),
        [
          [1, "Y", false],
          [2, "X", true],
          [3, "B", true],
          [4, "A", true],
        ],
      )
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("a thread keeps the learning tools' calls without their answer keys, for every agent", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const thread = threadOf(subject)
      const threads = yield* Threads
      const brief = { subject: { name: "The language" }, questions: [{ id: "Q1", prompt: "Which?", expected: "The key", check: "roadbook run" }], open: "Q1" }
      yield* threads
        .appendFromAgent(thread, [
          {
            type: "item.added",
            item: {
              id: "toolu_ask",
              type: "tool_call",
              name: "quiz_ask",
              server: "huntaway",
              kind: "mcp",
              status: "running",
              input: { kind: "pick", prompt: "Which?", expected: "The key", check: "roadbook run" },
            },
          },
          {
            type: "item.added",
            item: { id: "toolu_get", type: "tool_call", name: "learning_get", server: "huntaway", kind: "mcp", status: "running", input: {} },
          },
          { type: "item.added", item: { id: "toolu_other", type: "tool_call", name: "Read", kind: "read", status: "running", input: { expected: "kept" } } },
        ])
        .pipe(Effect.orDie)
      // The result comes later, as a patch of the call.
      const text = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(brief).pipe(Effect.orDie)
      yield* threads
        .appendFromAgent(thread, [
          { type: "item.updated", item_id: "toolu_get", patch: { status: "completed", result: { content: text } } },
          { type: "item.updated", item_id: "toolu_ask", patch: { input: { prompt: "Which?", expected: "The key" }, status: "completed" } },
        ])
        .pipe(Effect.orDie)
      // As a client reads it: the window `threads.watch` starts with.
      const [first] = yield* threads.watch(thread, { limit: 50 }).pipe(Stream.take(1), Stream.runCollect, Effect.orDie)
      const items = isSnapshot(first) ? first.items : assert.fail("no snapshot")
      const shown = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(items).pipe(Effect.orDie)
      assert.notInclude(shown, "The key")
      assert.notInclude(shown, "roadbook run")
      assert.include(shown, "kept", "another tool's input is as it was")
      const get = items.find((i) => i.id === "toolu_get")
      const content = get?.type === "tool_call" ? (get.result?.content ?? "") : ""
      assert.include(content, '"prompt":"Which?"')
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("quiz_ask records the question and opens its card; the answer on the card reaches the agent and the record", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const thread = threadOf(subject)
      const me = yield* fakeAgent({ task: threadOf(subject) })
      ok(yield* call(me, "learning_set", TWO))
      const asked = ok(yield* call(me, "quiz_ask", ask("pick", ["O1"], { prompt: "Which state?\n\nIt has two.", commit: "def5678" })))
      assert.deepStrictEqual(asked, { ok: true, question: "Q1", note: QUIZ_ASKED })
      // The run ends in Needs attention with it.
      assert.strictEqual((yield* me.row).attention, "Q1 · pick: Which state?")
      const card = yield* lastCard(thread)
      assert.deepStrictEqual(
        card.questions[0].options?.map((o) => o.label),
        ["A", "B", "C", QUIZ_HINT, QUIZ_DONT_KNOW],
      )
      assert.strictEqual(card.questions[0].question, "Which state?\n\nIt has two.")
      const quiz = quizCardOf(card) ?? assert.fail("not a quiz card")
      assert.deepStrictEqual([quiz.number, quiz.kind, quiz.objectives, quiz.final, quiz.options], [1, "pick", ["O1"], false, ["A", "B", "C"]])
      assert.notInclude(
        yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(card).pipe(Effect.orDie),
        "The pick answer",
        "the answer key isn't on the card",
      )
      const [q] = yield* (yield* LearningRepo).questions([subject.id])
      assert.deepStrictEqual([q?.expected, q?.commit, q?.request_id], ["The pick answer", "def5678", card.id])
      // A client doesn't get the answer key while it's open.
      const detail = yield* (yield* Learning).subject(subject.id)
      assert.deepStrictEqual([detail.questions[0]?.expected, detail.questions[0]?.prompt], [null, "Which state?\n\nIt has two."])
      // Another question waits for its mark.
      assert.include(err(yield* call(me, "quiz_ask", ask("read", ["O2"]))), "Q1 is still open")

      // A hint, asked while the agent's run is live: the message is steered into it, and its card is settled.
      const hinting = yield* (yield* Questions).answer(thread, card.id, { choices: [QUIZ_HINT] }).pipe(Effect.orDie)
      const steer = hinting.steering.at(-1) ?? assert.fail("the hint wasn't steered")
      assert.strictEqual(steer.text, "Q1: a hint, please.")
      assert.strictEqual((yield* (yield* LearningRepo).question(quiz.question_id))?.hinted, true)
      assert.isDefined((yield* lastCard(thread)).resolution)
      assert.include(err(yield* call(me, "quiz_hint", { hint: " " })), "needs the hint")
      // The agent takes the message in (its user message is written now, after the card), then gives its hint: the
      // card opens again after the message, with the hint, and the run waits on it again.
      assert.isTrue(yield* (yield* RunInput).steered(yield* me.row, steer.id))
      assert.isNull((yield* me.row).attention)
      assert.deepStrictEqual(ok(yield* call(me, "quiz_hint", { hint: "Look at the timer" })), { ok: true, question: "Q1", note: QUIZ_HINTED })
      assert.strictEqual((yield* me.row).attention, "Q1 · pick: Which state?")
      const again = yield* lastCard(thread)
      assert.notStrictEqual(again.id, card.id)
      assert.isUndefined(again.resolution)
      assert.deepStrictEqual([quizCardOf(again)?.question_id, quizCardOf(again)?.hint], [quiz.question_id, "Look at the timer"])
      assert.strictEqual(again.questions[0].question, "Which state?\n\nIt has two.\n\n**Hint:** Look at the timer")
      assert.strictEqual((yield* (yield* LearningRepo).question(quiz.question_id))?.request_id, again.id)
      // The answer, on the card opened again: the conversation hasn't moved past it.
      const said = sentTexts(yield* (yield* Questions).answer(thread, again.id, { choices: ["B"] }).pipe(Effect.orDie))
      assert.strictEqual(said.at(-1), "Q1, my answer: B")
      const answered = yield* (yield* LearningRepo).question(quiz.question_id)
      assert.deepStrictEqual([answered?.answer, answered?.answered_at !== null, answered?.mark, answered?.hinted], ["B", true, null, true])
      assert.include(err(yield* call(me, "quiz_hint", { hint: "Another" })), "answered already")

      // Marked: correct with a hint moves nothing; the answer key is a client's now.
      const marked = ok(yield* call(me, "quiz_mark", { mark: "correct", feedback: "Right: `spec/execution.md:40`" }))
      assert.deepStrictEqual([marked["question"], levelOf(marked, "O1"), at(marked, "moved")], ["Q1", "shaky", [{ id: "O1", was: "new", is: "shaky" }]])
      assert.strictEqual((yield* (yield* Learning).subject(subject.id)).questions[0]?.expected, "The pick answer")

      // A code question on the next one; "I don't know" is an answer.
      ok(yield* call(me, "quiz_ask", ask("write", ["O2"], { starter: "machine Door {}", language: "roadbook", check: "roadbook check" })))
      const code = yield* lastCard(thread)
      assert.deepStrictEqual(
        code.questions[0].options?.map((o) => o.label),
        [QUIZ_HINT, QUIZ_DONT_KNOW],
      )
      assert.deepStrictEqual([quizCardOf(code)?.starter, quizCardOf(code)?.language], ["machine Door {}", "roadbook"])
      const dontKnow = yield* (yield* Questions).answer(thread, code.id, { choices: [QUIZ_DONT_KNOW] }).pipe(Effect.orDie)
      assert.strictEqual(sentTexts(dontKnow).at(-1), "Q2: I don't know.")
      ok(yield* call(me, "quiz_mark", { mark: "wrong", feedback: "Here is how" }))
      const [, q2] = yield* (yield* LearningRepo).questions([subject.id])
      assert.deepStrictEqual([q2?.answer, q2?.mark, q2?.check], [QUIZ_DONT_KNOW, "wrong", "roadbook check"])

      // A multi-line answer, as code is.
      ok(yield* call(me, "quiz_ask", ask("predict", ["O1"])))
      const typed = yield* (yield* Questions).answer(thread, (yield* lastCard(thread)).id, { text: "Checkout\nattempts = 4" }).pipe(Effect.orDie)
      assert.strictEqual(sentTexts(typed).at(-1), "Q3, my answer:\n\nCheckout\nattempts = 4")
    }).pipe(Effect.provide(TestMcp())),
  )

  // HE-134
  it.effect("quiz_prepare keeps a builder's question with its answer for the thread to ask by its id, which nothing a client reads holds", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { project, subject } = yield* board
      const thread = threadOf(subject)
      const repo = yield* LearningRepo
      const me = yield* fakeAgent({ task: thread })
      ok(yield* call(me, "learning_set", TWO))
      // The builder (a subagent of the thread's run, so the thread's caller) hands over two questions.
      const KEY = "State B, by spec/execution.md:40"
      const first = ok(
        yield* call(me, "quiz_prepare", ask("pick", ["O1"], { prompt: "Which state?\n\nIt has two.", expected: KEY, check: "roadbook run a.road" })),
      )
      assert.deepStrictEqual(first, { ok: true, prepared: "P1", note: QUIZ_PREPARED })
      assert.strictEqual(at(ok(yield* call(me, "quiz_prepare", ask("write", ["O2"], { starter: "fn main() {}", language: "rust" }))), "prepared"), "P2")
      // Nothing is asked or shown yet: no question, no card, and the run isn't waiting.
      assert.deepStrictEqual([(yield* repo.questions([subject.id])).length, (yield* cards(thread)).length, (yield* me.row).attention], [0, 0, null])
      // The thread reads what is prepared, without the answers.
      const before = ok(yield* call(me, "learning_get", {}))
      assert.deepStrictEqual(at(before, "prepared"), [
        { id: "P1", objectives: ["O1"], kind: "pick", final: false, prompt: "Which state?" },
        { id: "P2", objectives: ["O2"], kind: "write", final: false, prompt: "A write question" },
      ])
      assert.notInclude(yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(before).pipe(Effect.orDie), KEY)
      // It asks one by its id, and nothing else: the card and the record are the question as it was prepared.
      assert.include(err(yield* call(me, "quiz_ask", { prepared: "P1", prompt: "Another?" })), "takes nothing else")
      assert.include(err(yield* call(me, "quiz_ask", { prepared: "P9" })), "no prepared question P9 (not asked yet: P1, P2)")
      assert.deepStrictEqual(ok(yield* call(me, "quiz_ask", { prepared: "P1" })), { ok: true, question: "Q1", note: QUIZ_ASKED })
      assert.strictEqual((yield* me.row).attention, "Q1 · pick: Which state?")
      const card = yield* lastCard(thread)
      const quiz = quizCardOf(card) ?? assert.fail("not a quiz card")
      assert.deepStrictEqual(
        [card.questions[0].question, quiz.kind, quiz.objectives, quiz.options],
        ["Which state?\n\nIt has two.", "pick", ["O1"], ["A", "B", "C"]],
      )
      const [q] = yield* repo.questions([subject.id])
      assert.deepStrictEqual([q?.expected, q?.check, q?.request_id], [KEY, "roadbook run a.road", card.id])
      // Once asked, the thread has what was expected, to mark against; the one left is still listed.
      const asked = ok(yield* call(me, "learning_get", {}))
      const record = at(asked, "questions")
      assert.deepStrictEqual([Array.isArray(record) ? at(record[0], "expected") : null, at(asked, "open")], [KEY, "Q1"])
      assert.deepStrictEqual(at(asked, "prepared"), [{ id: "P2", objectives: ["O2"], kind: "write", final: false, prompt: "A write question" }])
      // A client doesn't: not in the subject, nor on the card.
      assert.isNull((yield* (yield* Learning).subject(subject.id)).questions[0]?.expected)
      assert.notInclude(yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(card).pipe(Effect.orDie), KEY)
      // A prepared question is asked once, and not while another is open.
      assert.include(err(yield* call(me, "quiz_ask", { prepared: "P2" })), "Q1 is still open")
      ok(yield* call(me, "quiz_mark", { mark: "correct" }))
      assert.include(err(yield* call(me, "quiz_ask", { prepared: "P1" })), "P1 was asked already, as Q1")
      // One whose objective was retired since isn't asked; what's prepared is checked as what's asked is.
      ok(yield* call(me, "learning_set", { objectives: [{ id: "O2", retired: true }] }))
      assert.include(err(yield* call(me, "quiz_ask", { prepared: "P2" })), "P2 tests O2, retired since it was prepared")
      assert.include(err(yield* call(me, "quiz_prepare", ask("read", ["O2"]))), "O2 is retired")
      assert.include(err(yield* call(me, "quiz_prepare", { ...ask("pick", ["O1"]), options: ["A"] })), "two at least")
      assert.include(err(yield* call(me, "quiz_prepare", { ...ask("read", ["O1"]), expected: " " })), "quiz_prepare needs expected")
      assert.include(err(yield* call(me, "quiz_ask", { objectives: ["O1"], prompt: "What?", expected: "This" })), "needs the question's kind")
      // Only a learning thread's run prepares one.
      const ordinary = yield* agentOn(yield* task(project, "Write the guide"))
      assert.strictEqual(err(yield* call(ordinary, "quiz_prepare", ask("read", ["O1"]))), NOT_A_LEARNING_THREAD("quiz_prepare"))

      // As a client reads the thread of a subject with a builder: the builder's call, its steps under it (its
      // `quiz_prepare` among them) and what it returned, then the thread's `quiz_ask` by the id and its `learning_get`.
      const threads = yield* Threads
      const brief = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(asked).pipe(Effect.orDie)
      yield* threads
        .appendFromAgent(thread, [
          {
            type: "item.added",
            item: {
              id: "toolu_builder",
              type: "tool_call",
              name: "Agent",
              kind: "subagent",
              status: "running",
              input: { subagent_type: "learning-builder", description: "Prepare a question", prompt: "Prepare a pick question on O1." },
            },
          },
          {
            type: "item.added",
            item: {
              id: "toolu_prepare",
              parent_id: "toolu_builder",
              type: "tool_call",
              name: "quiz_prepare",
              server: "huntaway",
              kind: "mcp",
              status: "running",
              input: { objectives: ["O1"], kind: "pick", prompt: "Which state?", options: ["A", "B"], expected: KEY, check: "roadbook run a.road" },
            },
          },
          {
            type: "item.added",
            item: { id: "toolu_asked", type: "tool_call", name: "quiz_ask", server: "huntaway", kind: "mcp", status: "running", input: { prepared: "P1" } },
          },
          {
            type: "item.added",
            item: { id: "toolu_read", type: "tool_call", name: "learning_get", server: "huntaway", kind: "mcp", status: "running", input: {} },
          },
        ])
        .pipe(Effect.orDie)
      yield* threads
        .appendFromAgent(thread, [
          // A later patch of the builder's call (its whole input again) is kept without the key too.
          { type: "item.updated", item_id: "toolu_prepare", patch: { input: { kind: "pick", prompt: "Which state?", expected: KEY }, status: "completed" } },
          { type: "item.updated", item_id: "toolu_prepare", patch: { result: { content: '{"ok":true,"prepared":"P1"}' } } },
          { type: "item.updated", item_id: "toolu_builder", patch: { status: "completed", result: { content: "P1 is prepared: a pick question on O1." } } },
          { type: "item.updated", item_id: "toolu_read", patch: { status: "completed", result: { content: brief } } },
        ])
        .pipe(Effect.orDie)
      const [window] = yield* threads.watch(thread, { limit: 50 }).pipe(Stream.take(1), Stream.runCollect, Effect.orDie)
      const items = isSnapshot(window) ? window.items : assert.fail("no snapshot")
      const shown = yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(items).pipe(Effect.orDie)
      assert.notInclude(shown, KEY)
      assert.notInclude(shown, "roadbook run a.road")
      // What isn't an answer is as it was: the question, and what the builder returned.
      const prepared = items.find((i) => i.id === "toolu_prepare")
      assert.deepStrictEqual(prepared?.type === "tool_call" ? prepared.input : null, { kind: "pick", prompt: "Which state?" })
      assert.include(shown, "P1 is prepared: a pick question on O1.")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("quiz_ask refuses what doesn't fit its kind or the subject", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const me = yield* fakeAgent({ task: threadOf(subject) })
      ok(yield* call(me, "learning_set", TWO))
      assert.include(err(yield* call(me, "quiz_ask", ask("read", ["O7"]))), "has no objective O7")
      assert.include(err(yield* call(me, "quiz_ask", ask("read", []))), "needs the objectives")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("pick", ["O1"]), options: ["A"] })), "two at least")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("pick", ["O1"]), options: ["A", QUIZ_HINT] })), "card's own")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("pick", ["O1"]), options: ["A", "A"] })), "different")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("read", ["O1"]), options: ["A", "B"] })), "Only a Pick question")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("read", ["O1"]), expected: " " })), "needs expected")
      assert.include(err(yield* call(me, "quiz_ask", { ...ask("read", ["O1"]), prompt: " " })), "prompt")
      ok(yield* call(me, "learning_set", { objectives: [{ id: "O1", retired: true }] }))
      assert.include(err(yield* call(me, "quiz_ask", ask("read", ["O1"]))), "O1 is retired")
      assert.deepStrictEqual(yield* (yield* LearningRepo).questions([subject.id]), [])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("quiz_mark marks only an open question, unless the user contested a mark", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const thread = threadOf(subject)
      const me = yield* fakeAgent({ task: threadOf(subject) })
      ok(yield* call(me, "learning_set", TWO))
      assert.include(err(yield* call(me, "quiz_mark", { mark: "correct" })), "No question is open")
      ok(yield* call(me, "quiz_ask", ask("read", ["O2"])))
      // Answered in a message instead of on the card: the agent gives the answer, and the card closes.
      const marked = ok(yield* call(me, "quiz_mark", { mark: "partly", answer: "It loops", feedback: "Half of it" }))
      assert.deepStrictEqual([marked["mark"], levelOf(marked, "O2")], ["partly", "shaky"])
      assert.isDefined((yield* lastCard(thread)).resolution)
      const [q] = yield* (yield* LearningRepo).questions([subject.id])
      assert.deepStrictEqual([q?.answer, q?.mark, q?.feedback], ["It loops", "partly", "Half of it"])
      assert.include(err(yield* call(me, "quiz_mark", { mark: "correct" })), "No question is open")
      assert.include(err(yield* call(me, "quiz_mark", { question: "Q1", mark: "correct" })), "Q1 isn't open: it's marked partly")
      assert.include(err(yield* call(me, "quiz_mark", { question: "Q9", mark: "correct" })), "no question Q9")
      assert.include(err(yield* call(me, "quiz_mark", { question: "Q1", mark: "correct", expected: "x" })), "contested")
      // Contested: marked again, with the answer key corrected.
      ok(yield* call(me, "quiz_mark", { question: "Q1", mark: "correct", contested: true, expected: "It loops back to Idle" }))
      const [contested] = yield* (yield* LearningRepo).questions([subject.id])
      assert.deepStrictEqual([contested?.mark, contested?.expected, contested?.feedback], ["correct", "It loops back to Idle", "Half of it"])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("learning_finish is refused, with what's left, until the rule says known; paused ends the sitting", () =>
    Effect.gen(function* () {
      yield* switchOn
      const { subject } = yield* board
      const thread = threadOf(subject)
      const me = yield* fakeAgent({ task: threadOf(subject) })
      ok(yield* call(me, "learning_set", TWO))
      assert.include(err(yield* call(me, "learning_finish", { summary: "Done" })), "Core objectives not solid yet: O1, O2")
      // Stop: the open question closes unanswered, its card with it.
      ok(yield* call(me, "quiz_ask", ask("pick", ["O1"])))
      const paused = ok(yield* call(me, "learning_finish", { paused: true, summary: "O1 next time" }))
      assert.strictEqual(paused["status"], "paused")
      assert.deepStrictEqual(
        [(yield* (yield* LearningRepo).questions([subject.id]))[0]?.mark, (yield* lastCard(thread)).resolution?.outcome],
        ["unanswered", "cancel"],
      )
      assert.deepStrictEqual(
        [(yield* (yield* LearningRepo).subject(subject.id))?.status, (yield* (yield* LearningRepo).subject(subject.id))?.summary],
        ["paused", "O1 next time"],
      )

      // Asked again, it's being learnt again; each objective made solid: two kinds, apart, one applied.
      const answerAndMark = (kind: string, objectives: ReadonlyArray<string>, extra: Readonly<Record<string, unknown>> = {}) =>
        Effect.gen(function* () {
          ok(yield* call(me, "quiz_ask", ask(kind, objectives, extra)))
          return ok(yield* call(me, "quiz_mark", { mark: "correct", feedback: "Right" }))
        })
      yield* answerAndMark("pick", ["O1"])
      assert.strictEqual((yield* (yield* LearningRepo).subject(subject.id))?.status, "learning")
      yield* answerAndMark("read", ["O2"])
      yield* answerAndMark("predict", ["O1"])
      const solid = yield* answerAndMark("write", ["O2"])
      assert.deepStrictEqual([levelOf(solid, "O1"), levelOf(solid, "O2"), solid["known"]], ["solid", "solid", false])
      assert.include(err(yield* call(me, "learning_finish", { summary: "Done" })), "ask the final task")
      // The final task, across the core objectives by default.
      const passed = yield* answerAndMark("write", [], { final: true })
      assert.strictEqual(passed["known"], true)
      assert.include(err(yield* call(me, "learning_finish", {})), "needs the summary")
      const known = ok(yield* call(me, "learning_finish", { summary: "Knows the language" }))
      assert.deepStrictEqual([known["status"], known["known"]], ["known", true])
      const after = yield* (yield* LearningRepo).subject(subject.id)
      assert.deepStrictEqual([after?.status, after?.summary, after?.known_at !== null], ["known", "Knows the language", true])
      const final = (yield* (yield* LearningRepo).questions([subject.id])).find((q) => q.final)
      assert.strictEqual(final?.objectives.length, 2)
    }).pipe(Effect.provide(TestMcp())),
  )
})
