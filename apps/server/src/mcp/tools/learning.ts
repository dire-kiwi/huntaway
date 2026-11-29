import { Effect, Schema } from "effect"
import { Tool } from "effect/ai"
import { Mark, QuestionKind } from "@huntaway/contracts"
import { MAX_PICK_OPTIONS, Quiz, quizMessage } from "../../learning/Quiz.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { ForPlanning, LearningOnly, Rerunnable, ToolError } from "../tool.ts"
import { threadTool } from "./common.ts"

// The board's learning tools (HE-128, docs/plan/16-learning.md, "The board tools"): `learning_get`, `quiz_ask`,
// `quiz_hint`, `quiz_mark`, `learning_finish` and HE-134's `quiz_prepare` (the builder's, for a question the thread then
// asks by its id), offered only to learning threads (`LearningOnly`) and acting on that thread's
// subject; and `learning_set`, which any task of a subject's project may call (or, for a subject of no project, any of
// its profile's tasks in none: HE-135), naming the subject, so a guide written in an ordinary task registers its
// objectives. What each does is `learning/Quiz.ts`'s.

const ObjectiveRef = Schema.String.annotate({ description: "An objective's id: O1, O2…" })

const Objective = Schema.Struct({
  id: Schema.optionalKey(
    ObjectiveRef.annotate({ description: "Its id (O3) to change it, or to add it with that id; leave out to add one with the next free id" }),
  ),
  text: Schema.optionalKey(Schema.String.annotate({ description: "One thing the user can do, starting with a verb (needed for a new one)" })),
  core: Schema.optionalKey(
    Schema.Boolean.annotate({ description: "Core (true, the default) or extra: the subject is known when every core objective is solid" }),
  ),
  refs: Schema.optionalKey(
    Schema.Array(Schema.String).annotate({
      description: "Where it is in the code: files, symbols, path:line. For a subject of no project, where it is in its sources: the guide's page, a link",
    }),
  ),
  kinds: Schema.optionalKey(
    Schema.Array(QuestionKind).annotate({ description: "The kinds of question that can test it (two at least, an applied one where something can check it)" }),
  ),
  check: Schema.optionalKey(
    Schema.NullOr(Schema.String).annotate({ description: "The command that checks an applied answer for it; null when only reading does" }),
  ),
  retired: Schema.optionalKey(Schema.Boolean.annotate({ description: "Take it out of the subject (it stays, with its questions; never deleted)" })),
})

export const LearningGet = Tool.make("learning_get", {
  description:
    "For a learning subject's thread: the subject, its objectives with their levels (new, shaky, solid) and what each still needs, the last " +
    "questions with what you expected and the marks, the open question if one is, and what the rule still wants before the subject is known. " +
    "Call it at the start of a sitting.",
  success: Schema.Unknown,
})
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const LearningSet = Tool.make("learning_set", {
  description:
    "Register or change a learning subject's objectives, its guide (a Docs document's slug) and the commit they were read at. In the " +
    "subject's own thread it's that subject; from any other task of the project, name it (as on the project's Learn page), and from a " +
    "task in no project, a subject of no project (as on the profile's Learn page). An objective " +
    "given with an id that exists is changed (only the fields given); one without, or with a new id, is added. Objectives aren't deleted: " +
    "retire one. Only while the learning experiment is on.",
  parameters: Schema.Struct({
    subject: Schema.optionalKey(Schema.String.annotate({ description: "The subject's name; defaults to the thread's own subject" })),
    guide: Schema.optionalKey(Schema.NullOr(Schema.String).annotate({ description: "The guide's Docs document (its slug)" })),
    commit: Schema.optionalKey(Schema.NullOr(Schema.String).annotate({ description: "The commit the objectives were read at (a subject of a project's)" })),
    objectives: Schema.optionalKey(Schema.Array(Objective).annotate({ description: "Objectives to add or change" })),
  }),
  success: Schema.Unknown,
}).annotate(ForPlanning, true)

/** A question's fields, as `quiz_ask` and `quiz_prepare` take them. */
const questionFields = {
  objectives: Schema.optionalKey(
    Schema.Array(ObjectiveRef).annotate({
      description: "The objectives it tests, the one it was chosen for first (a final task: all the core ones by default)",
    }),
  ),
  options: Schema.optionalKey(Schema.Array(Schema.String).annotate({ description: "A Pick question's options, all plausible, in a random order" })),
  starter: Schema.optionalKey(Schema.String.annotate({ description: "Code the answer starts from (Fix: the broken code; Write: a skeleton)" })),
  language: Schema.optionalKey(Schema.String.annotate({ description: "The starter code's language (rust, ts…)" })),
  check: Schema.optionalKey(Schema.String.annotate({ description: "For a code question, the command that checks an answer" })),
  final: Schema.optionalKey(Schema.Boolean.annotate({ description: "The subject's final task, once every core objective is solid" })),
  commit: Schema.optionalKey(Schema.String.annotate({ description: "The commit you made it from (default: the subject's)" })),
}
const Kind = QuestionKind.annotate({ description: "pick, find, read, explain, predict, fix or write" })
const Prompt = Schema.String.annotate({
  description: "The question as the user reads it (Markdown; code in fenced blocks without the comments that explain it)",
})
const Expected = Schema.String.annotate({ description: "The answer you established before asking: what the answer is marked against" })

export const QuizAsk = Tool.make("quiz_ask", {
  description:
    "For a learning subject's thread: ask the user one question, shown as a question card in the thread, and record it. Establish the " +
    "answer first, from the repository (read the code or run the command in this turn) or, for a subject of no project, from a source " +
    "you read in this turn, and give it as expected: the user never sees it " +
    "until the question is marked. Or ask a question prepared with quiz_prepare: give prepared (P3) and nothing else. After calling it, " +
    "end your turn without the answer or a hint to it; the user's answer comes as their " +
    "next message (an option, their text or code, 'I don't know', or a request for a hint: give one with quiz_hint, and their answer " +
    `then counts as hinted). A Pick question has 2 to ${MAX_PICK_OPTIONS} options. Refused while a question is open: mark it first.`,
  parameters: Schema.Struct({
    prepared: Schema.optionalKey(
      Schema.String.annotate({ description: "A question prepared with quiz_prepare (P3), asked as it was prepared: give nothing else with it" }),
    ),
    kind: Schema.optionalKey(Kind),
    prompt: Schema.optionalKey(Prompt),
    expected: Schema.optionalKey(Expected),
    ...questionFields,
  }),
  success: Schema.Struct({ ok: Schema.Boolean, question: Schema.String, note: Schema.String }),
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const QuizPrepare = Tool.make("quiz_prepare", {
  description:
    "For a learning subject's builder (the learning-builder subagent of its thread): hand the board one question you prepared, with the " +
    "answer you established (from the repository, or for a subject of no project from a source you read) as expected. The board keeps it, and answers with its id (P3): the thread asks it with " +
    "quiz_ask and that id, and reads what was expected from learning_get once it's asked. Nothing is shown to the user. Return the id to " +
    `the thread, never the answer: the user can read what you return. A Pick question has 2 to ${MAX_PICK_OPTIONS} options.`,
  parameters: Schema.Struct({ kind: Kind, prompt: Prompt, expected: Expected, ...questionFields }),
  success: Schema.Struct({ ok: Schema.Boolean, prepared: Schema.String, note: Schema.String }),
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const QuizHint = Tool.make("quiz_hint", {
  description:
    "For a learning subject's thread: when the user asks for a hint on the open question ('Q3: a hint, please.'), give one that " +
    "doesn't give the answer away. Its card opens again with the hint for their answer, which counts as hinted. After calling it, " +
    "end your turn without the answer; their answer comes as their next message.",
  parameters: Schema.Struct({ hint: Schema.String.annotate({ description: "The hint, as the user reads it on the card (Markdown)" }) }),
  success: Schema.Struct({ ok: Schema.Boolean, question: Schema.String, note: Schema.String }),
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const QuizMark = Tool.make("quiz_mark", {
  description:
    "For a learning subject's thread: record your mark of the user's answer to the open question (correct, partly or wrong; 'I don't know' " +
    "is wrong; unanswered when they moved on without answering), your feedback, and whether they had a hint. Answers with the levels now and " +
    "what the rule still wants. To change a mark the user contested, name the question and give contested: true.",
  parameters: Schema.Struct({
    question: Schema.optionalKey(Schema.String.annotate({ description: "The question (Q7); defaults to the open one" })),
    mark: Mark,
    feedback: Schema.optionalKey(
      Schema.String.annotate({ description: "What was right, what was missing, and where it is (path:line, or the guide's page and the source)" }),
    ),
    hinted: Schema.optionalKey(Schema.Boolean.annotate({ description: "They had a hint before answering (the board knows of a hint asked on the card)" })),
    answer: Schema.optionalKey(Schema.String.annotate({ description: "What they answered, if it came as a message rather than on the card" })),
    contested: Schema.optionalKey(Schema.Boolean.annotate({ description: "Change the mark of a question marked already" })),
    expected: Schema.optionalKey(Schema.String.annotate({ description: "With contested: the answer key, corrected" })),
  }),
  success: Schema.Unknown,
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const LearningFinish = Tool.make("learning_finish", {
  description:
    "For a learning subject's thread: mark the subject known, with your summary (what the user knows, what took several tries, what to " +
    "learn next). Refused, with what is left, until every core objective is solid and the final task is passed. With paused: true, end the " +
    "sitting instead (an open question is closed unanswered), with a summary of where the user is.",
  parameters: Schema.Struct({
    summary: Schema.optionalKey(Schema.String.annotate({ description: "What the user knows now (or, paused, where they are)" })),
    paused: Schema.optionalKey(Schema.Boolean.annotate({ description: "End the sitting: the subject is paused, not known" })),
  }),
  success: Schema.Unknown,
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

/** What `quiz_hint` tells the agent. */
export const QUIZ_HINTED =
  "The user is shown the question's card again, with your hint. End your turn now, without the answer; their answer comes as their next message."

/** What `quiz_prepare` tells the agent (the builder). */
export const QUIZ_PREPARED =
  "The board has the question, with its answer. Return this id to the thread, which asks it with quiz_ask's prepared; don't return the answer or a hint to it."

/** What `quiz_ask` tells the agent. */
export const QUIZ_ASKED =
  "The user is shown the question card. End your turn now, without the answer or a hint to it; their answer comes as their next message."

const told = <A, R>(self: Effect.Effect<A, Parameters<typeof quizMessage>[0], R>) => Effect.mapError(self, (e) => ToolError.other(quizMessage(e)))

/** The learning tools' handlers. */
export const learningTools = Effect.gen(function* () {
  const quiz = yield* Quiz
  const runs = yield* RunRepo

  const learningGet = threadTool(LearningGet, (_params, caller) => told(quiz.brief(caller.task)))
  const learningSet = threadTool(LearningSet, (params, caller) => told(quiz.set(caller.task, params)))
  const quizAsk = threadTool(QuizAsk, (params, caller) =>
    Effect.gen(function* () {
      const asked = yield* told(quiz.ask(caller.task, caller.call_id, params))
      // Read when the run ends: it ends in Needs attention, waiting on the card.
      yield* runs.update(caller.run.id, { attention: asked.attention })
      return { ok: true, question: asked.id, note: QUIZ_ASKED }
    }),
  )
  const quizPrepare = threadTool(QuizPrepare, (params, caller) =>
    Effect.map(told(quiz.prepare(caller.task, params)), (made) => ({ ok: true, prepared: made.id, note: QUIZ_PREPARED })),
  )
  const quizHint = threadTool(QuizHint, (params, caller) =>
    Effect.gen(function* () {
      const hinted = yield* told(quiz.hint(caller.task, caller.call_id, params))
      // As after quiz_ask: the run ends in Needs attention, waiting on the card.
      yield* runs.update(caller.run.id, { attention: hinted.attention })
      return { ok: true, question: hinted.id, note: QUIZ_HINTED }
    }),
  )
  const quizMark = threadTool(QuizMark, (params, caller) => told(quiz.mark(caller.task, params)))
  const learningFinish = threadTool(LearningFinish, (params, caller) => told(quiz.finish(caller.task, params)))

  return { learningGet, learningSet, quizAsk, quizPrepare, quizHint, quizMark, learningFinish }
})
