import { Effect, Schema } from "effect"
import { Mark, QuestionKind } from "@huntaway/contracts"
import { Guide } from "../../learning/Guide.ts"
import { GUIDE_DIR } from "../../learning/guideText.ts"
import { MAX_PICK_OPTIONS, Quiz, quizMessage } from "../../learning/Quiz.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { ToolError } from "../tool.ts"
import { ann, boardDef, boardDefOf, LEARN_FLAGS, opt, optAnn, optBool, optNullStr, optStr, optStrArr, str } from "../toolHelpers.ts"
import { threadTool } from "./common.ts"

const ObjectiveRef = str("An objective's id: O1, O2…")
const Objective = Schema.Struct({
  id: optAnn(ObjectiveRef, "Its id (O3) to change it, or to add it with that id; leave out to add one with the next free id"),
  text: optStr("One thing the user can do, starting with a verb (needed for a new one)"),
  core: optBool("Core (true, the default) or extra: the subject is known when every core objective is solid"),
  refs: optStrArr("Where it is in the code: files, symbols, path:line. For a subject of no project, where it is in its sources: the guide's page, a link"),
  kinds: optAnn(Schema.Array(QuestionKind), "The kinds of question that can test it (two at least, an applied one where something can check it)"),
  check: optNullStr("The command that checks an applied answer for it; null when only reading does"),
  retired: optBool("Take it out of the subject (it stays, with its questions; never deleted)"),
})

export const LearningGet = boardDef(
  "learning_get",
  "For a learning subject's thread: the subject, its objectives with their levels (new, shaky, solid) and what each still needs, the last " +
    "questions with what you expected and the marks, the open question if one is, what the rule still wants before the subject is known, " +
    "its guide's pages, and the questions the user asked on the guide that still wait for your answer (guide_questions: answer each with " +
    "guide_answer). Call it at the start of a sitting.",
  {},
  { ...LEARN_FLAGS, rerunnable: true },
)

export const LearningSet = boardDef(
  "learning_set",
  "Register or change a learning subject's objectives, a Docs document it refers to (its slug) and the commit they were read at. In the " +
    "subject's own thread it's that subject; from any other task of the project, name it (as on the project's Learn page), and from a " +
    "task in no project, a subject of no project (as on the profile's Learn page). An objective " +
    "given with an id that exists is changed (only the fields given); one without, or with a new id, is added. Objectives aren't deleted: " +
    "retire one. Only while the learning experiment is on.",
  {
    subject: optStr("The subject's name; defaults to the thread's own subject"),
    guide: optNullStr("A Docs document the subject refers to (its slug). Its guide itself is published with guide_publish"),
    commit: optNullStr("The commit the objectives were read at (a subject of a project's)"),
    objectives: optAnn(Schema.Array(Objective), "Objectives to add or change"),
  },
  { planning: true },
)

const questionFields = {
  objectives: optAnn(Schema.Array(ObjectiveRef), "The objectives it tests, the one it was chosen for first (a final task: all the core ones by default)"),
  options: optStrArr("A Pick question's options, all plausible, in a random order"),
  starter: optStr("Code the answer starts from (Fix: the broken code; Write: a skeleton)"),
  language: optStr("The starter code's language (rust, ts…)"),
  check: optStr("For a code question, the command that checks an answer"),
  final: optBool("The subject's final task, once every core objective is solid"),
  commit: optStr("The commit you made it from (default: the subject's)"),
}
const Kind = ann(QuestionKind, "pick, find, read, explain, predict, fix or write")
const Prompt = str("The question as the user reads it (Markdown; code in fenced blocks without the comments that explain it)")
const Expected = str("The answer you established before asking: what the answer is marked against")
const questionRes = Schema.Struct({ ok: Schema.Boolean, question: Schema.String, note: Schema.String })

export const QuizAsk = boardDefOf(
  "quiz_ask",
  "For a learning subject's thread: ask the user one question, shown as a question card in the thread, and record it. Establish the " +
    "answer first, from the repository (read the code or run the command in this turn) or, for a subject of no project, from a source " +
    "you read in this turn, and give it as expected: the user never sees it " +
    "until the question is marked. Or ask a question prepared with quiz_prepare: give prepared (P3) and nothing else. After calling it, " +
    "end your turn without the answer or a hint to it; the user's answer comes as their " +
    "next message (an option, their text or code, 'I don't know', or a request for a hint: give one with quiz_hint, and their answer " +
    `then counts as hinted). A Pick question has 2 to ${MAX_PICK_OPTIONS} options. Refused while a question is open: mark it first.`,
  {
    prepared: optStr("A question prepared with quiz_prepare (P3), asked as it was prepared: give nothing else with it"),
    kind: opt(Kind),
    prompt: opt(Prompt),
    expected: opt(Expected),
    ...questionFields,
  },
  questionRes,
  LEARN_FLAGS,
)

export const QuizPrepare = boardDefOf(
  "quiz_prepare",
  "For a learning subject's builder (the learning-builder subagent of its thread): hand the board one question you prepared, with the " +
    "answer you established (from the repository, or for a subject of no project from a source you read) as expected. The board keeps it, and answers with its id (P3): the thread asks it with " +
    "quiz_ask and that id, and reads what was expected from learning_get once it's asked. Nothing is shown to the user. Return the id to " +
    `the thread, never the answer: the user can read what you return. A Pick question has 2 to ${MAX_PICK_OPTIONS} options.`,
  { kind: Kind, prompt: Prompt, expected: Expected, ...questionFields },
  Schema.Struct({ ok: Schema.Boolean, prepared: Schema.String, note: Schema.String }),
  LEARN_FLAGS,
)

export const QuizHint = boardDefOf(
  "quiz_hint",
  "For a learning subject's thread: when the user asks for a hint on the open question ('Q3: a hint, please.'), give one that " +
    "doesn't give the answer away. Its card opens again with the hint for their answer, which counts as hinted. After calling it, " +
    "end your turn without the answer; their answer comes as their next message.",
  { hint: str("The hint, as the user reads it on the card (Markdown)") },
  questionRes,
  LEARN_FLAGS,
)

export const QuizMark = boardDef(
  "quiz_mark",
  "For a learning subject's thread: record your mark of the user's answer to the open question (correct, partly or wrong; 'I don't know' " +
    "is wrong; unanswered when they moved on without answering), your feedback, and whether they had a hint. Answers with the levels now and " +
    "what the rule still wants. To change a mark the user contested, name the question and give contested: true.",
  {
    question: optStr("The question (Q7); defaults to the open one"),
    mark: Mark,
    feedback: optStr("What was right, what was missing, and where it is (path:line, or the guide's page and the source)"),
    hinted: optBool("They had a hint before answering (the board knows of a hint asked on the card)"),
    answer: optStr("What they answered, if it came as a message rather than on the card"),
    contested: optBool("Change the mark of a question marked already"),
    expected: optStr("With contested: the answer key, corrected"),
  },
  LEARN_FLAGS,
)

export const LearningFinish = boardDef(
  "learning_finish",
  "For a learning subject's thread: mark the subject known, with your summary (what the user knows, what took several tries, what to " +
    "learn next). Refused, with what is left, until every core objective is solid and the final task is passed. With paused: true, end the " +
    "sitting instead (an open question is closed unanswered), with a summary of where the user is.",
  { summary: optStr("What the user knows now (or, paused, where they are)"), paused: optBool("End the sitting: the subject is paused, not known") },
  LEARN_FLAGS,
)

export const GuidePublish = boardDef(
  "guide_publish",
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
  {
    pages: optStrArr(
      `The pages in reading order, by their files' names without .md (index, how-it-runs…). Left out: every page in ${GUIDE_DIR}/, index first, then by name`,
    ),
  },
  LEARN_FLAGS,
)

export const GuideAnswer = boardDef(
  "guide_answer",
  "For a learning subject's thread: answer a question the user asked on a passage of the guide ('A question on the guide, C3, …'). " +
    "Your answer shows under that passage, so write it for someone reading the guide there: explain the passage from the code " +
    "(read it first), with path:line where it helps. Don't answer in a message instead. If a quiz question was waiting for an answer, " +
    "its card is opened again: end your turn without its answer.",
  { comment: str("The question's id: C3"), answer: str("The answer, as the user reads it under the passage (Markdown)") },
  LEARN_FLAGS,
)

export const QUIZ_REOPENED = (question: string) =>
  `${question} was waiting for the user's answer: its card is open again under this. End your turn now, without its answer or a hint to it.`
export const QUIZ_HINTED =
  "The user is shown the question's card again, with your hint. End your turn now, without the answer; their answer comes as their next message."
export const QUIZ_PREPARED =
  "The board has the question, with its answer. Return this id to the thread, which asks it with quiz_ask's prepared; don't return the answer or a hint to it."
export const QUIZ_ASKED =
  "The user is shown the question card. End your turn now, without the answer or a hint to it; their answer comes as their next message."

const told = <A, R>(self: Effect.Effect<A, Parameters<typeof quizMessage>[0], R>) => Effect.mapError(self, (e) => ToolError.other(quizMessage(e)))

export const learningTools = Effect.gen(function* () {
  const quiz = yield* Quiz
  const guide = yield* Guide
  const runs = yield* RunRepo

  return {
    learningGet: threadTool(LearningGet, (_params, caller) =>
      told(Effect.all([quiz.brief(caller.task), guide.brief(caller.task)], { concurrency: 1 })).pipe(
        Effect.map(([record, pages]) => ({ ...record, ...pages })),
      ),
    ),
    learningSet: threadTool(LearningSet, (params, caller) => told(quiz.set(caller.task, params))),
    quizAsk: threadTool(QuizAsk, (params, caller) =>
      Effect.gen(function* () {
        const asked = yield* told(quiz.ask(caller.task, caller.call_id, params))
        yield* runs.update(caller.run.id, { attention: asked.attention })
        return { ok: true, question: asked.id, note: QUIZ_ASKED }
      }),
    ),
    quizPrepare: threadTool(QuizPrepare, (params, caller) =>
      Effect.map(told(quiz.prepare(caller.task, params)), (made) => ({ ok: true, prepared: made.id, note: QUIZ_PREPARED })),
    ),
    quizHint: threadTool(QuizHint, (params, caller) =>
      Effect.gen(function* () {
        const hinted = yield* told(quiz.hint(caller.task, caller.call_id, params))
        yield* runs.update(caller.run.id, { attention: hinted.attention })
        return { ok: true, question: hinted.id, note: QUIZ_HINTED }
      }),
    ),
    quizMark: threadTool(QuizMark, (params, caller) => told(quiz.mark(caller.task, params))),
    learningFinish: threadTool(LearningFinish, (params, caller) => told(quiz.finish(caller.task, params))),
    guidePublish: threadTool(GuidePublish, (params, caller) => told(guide.publish(caller.task, params))),
    guideAnswer: threadTool(GuideAnswer, (params, caller) =>
      Effect.gen(function* () {
        const answered = yield* told(guide.answer(caller.task, params))
        const again = yield* told(quiz.reopen(caller.task, caller.call_id))
        if (again === null) return answered
        yield* runs.update(caller.run.id, { attention: again.attention })
        return { ...answered, quiz: QUIZ_REOPENED(again.id) }
      }),
    ),
  }
})
