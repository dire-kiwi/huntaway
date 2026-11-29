import { Effect, Schema } from "effect"
import { Tool } from "effect/ai"
import { Mark, QuestionKind } from "@huntaway/contracts"
import { Guide } from "../../learning/Guide.ts"
import { GUIDE_DIR } from "../../learning/guideText.ts"
import { MAX_PICK_OPTIONS, Quiz, quizMessage } from "../../learning/Quiz.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { ForPlanning, LearningOnly, Rerunnable, ToolError } from "../tool.ts"
import { threadTool } from "./common.ts"

// The board's learning tools (HE-128, docs/plan/16-learning.md, "The board tools"): `learning_get`, `quiz_ask`,
// `quiz_hint`, `quiz_mark`, `learning_finish` and HE-134's `quiz_prepare` (the builder's, for a question the thread then
// asks by its id), offered only to learning threads (`LearningOnly`) and acting on that thread's
// subject; and `learning_set`, which any task of a subject's project may call (or, for a subject of no project, any of
// its profile's tasks in none: HE-135), naming the subject, so a task that isn't the subject's thread registers its
// objectives. What each does is `learning/Quiz.ts`'s. HE-137: `guide_publish` and `guide_answer`, for the subject's
// guide on the board (`learning/Guide.ts`), a learning thread's too.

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
    "questions with what you expected and the marks, the open question if one is, what the rule still wants before the subject is known, " +
    "its guide's pages, and the questions the user asked on the guide that still wait for your answer (guide_questions: answer each with " +
    "guide_answer). Call it at the start of a sitting.",
  success: Schema.Unknown,
})
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const LearningSet = Tool.make("learning_set", {
  description:
    "Register or change a learning subject's objectives, a Docs document it refers to (its slug) and the commit they were read at. In the " +
    "subject's own thread it's that subject; from any other task of the project, name it (as on the project's Learn page), and from a " +
    "task in no project, a subject of no project (as on the profile's Learn page). An objective " +
    "given with an id that exists is changed (only the fields given); one without, or with a new id, is added. Objectives aren't deleted: " +
    "retire one. Only while the learning experiment is on.",
  parameters: Schema.Struct({
    subject: Schema.optionalKey(Schema.String.annotate({ description: "The subject's name; defaults to the thread's own subject" })),
    guide: Schema.optionalKey(
      Schema.NullOr(Schema.String).annotate({
        description: "A Docs document the subject refers to (its slug). Its guide itself is published with guide_publish",
      }),
    ),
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

export const GuidePublish = Tool.make("guide_publish", {
  description:
    `For a learning subject's thread: publish the subject's guide to the board, where the user reads it on the subject's page. Write each ` +
    `page as a Markdown file in ${GUIDE_DIR}/ in your folder first (${GUIDE_DIR}/index.md, ${GUIDE_DIR}/how-it-runs.md…: its title is its first ` +
    "# heading), then call this. It reads the folder, checks every page, and makes them the guide: every page is replaced, so " +
    "call it again after any change. A page is ordinary Markdown (GFM, Mermaid in ```mermaid fences), plus two fences of the board's: " +
    "```editor repo:<path> lines=12-30 is a code editor on a file of the project's repository (or work:<path>, a file in your folder, " +
    "such as an exercise's starter), with the language server's hovers and definitions, which the user may edit (their copy is kept " +
    'apart: the file isn\'t changed); it also takes height=<lines>, title="…" and readonly. ```answer holds an answer kept folded ' +
    "until the user opens it. It refuses, saying what to fix, when a page can't be read, an editor's file isn't there or its lines " +
    "aren't in it; warnings are published all the same. A question the user asked on a page that is no longer in the guide is " +
    "moved to the page that has its passage now, else to the first page (questions_moved says which).",
  parameters: Schema.Struct({
    pages: Schema.optionalKey(
      Schema.Array(Schema.String).annotate({
        description: `The pages in reading order, by their files' names without .md (index, how-it-runs…). Left out: every page in ${GUIDE_DIR}/, index first, then by name`,
      }),
    ),
  }),
  success: Schema.Unknown,
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

export const GuideAnswer = Tool.make("guide_answer", {
  description:
    "For a learning subject's thread: answer a question the user asked on a passage of the guide ('A question on the guide, C3, …'). " +
    "Your answer shows under that passage, so write it for someone reading the guide there: explain the passage from the code " +
    "(read it first), with path:line where it helps. Don't answer in a message instead. If a quiz question was waiting for an answer, " +
    "its card is opened again: end your turn without its answer.",
  parameters: Schema.Struct({
    comment: Schema.String.annotate({ description: "The question's id: C3" }),
    answer: Schema.String.annotate({ description: "The answer, as the user reads it under the passage (Markdown)" }),
  }),
  success: Schema.Unknown,
})
  .annotate(ForPlanning, true)
  .annotate(LearningOnly, true)

/** What `guide_answer` tells the agent when a quiz question's card was opened again. */
export const QUIZ_REOPENED = (question: string) =>
  `${question} was waiting for the user's answer: its card is open again under this. End your turn now, without its answer or a hint to it.`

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
  const guide = yield* Guide
  const runs = yield* RunRepo

  const learningGet = threadTool(LearningGet, (_params, caller) =>
    told(Effect.all([quiz.brief(caller.task), guide.brief(caller.task)], { concurrency: 1 })).pipe(Effect.map(([record, pages]) => ({ ...record, ...pages }))),
  )
  const guidePublish = threadTool(GuidePublish, (params, caller) => told(guide.publish(caller.task, params)))
  const guideAnswer = threadTool(GuideAnswer, (params, caller) =>
    Effect.gen(function* () {
      const answered = yield* told(guide.answer(caller.task, params))
      // The message that asked moved the conversation past an open question's card: it's opened again, and the run
      // ends waiting on it, as after quiz_ask.
      const again = yield* told(quiz.reopen(caller.task, caller.call_id))
      if (again === null) return answered
      yield* runs.update(caller.run.id, { attention: again.attention })
      return { ...answered, quiz: QUIZ_REOPENED(again.id) }
    }),
  )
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

  return { learningGet, learningSet, quizAsk, quizPrepare, quizHint, quizMark, learningFinish, guidePublish, guideAnswer }
})
