import { Option, Schema } from "effect"
import { ObjectiveId, ProfileId, ProjectId, QuestionId, SubjectId, TaskId } from "./ids.ts"
import { Effort } from "./task.ts"
import { Timestamp } from "./time.ts"

// Learning (HE-125, docs/plan/16-learning.md): a profile's subjects, each learnt on its own in its own thread, with its
// objectives and the record of every question asked on it. A subject is a part of one of the profile's projects, or of
// no project (HE-135: "rocket engines"). The level of each objective, and whether the subject is known, are worked out
// by the server from the questions (`learning/decide.ts`), never stored or set by hand.

/** The kinds of question, easiest first, as the `learning-quiz` skill orders them. */
export const QuestionKind = Schema.Literals(["pick", "find", "read", "explain", "predict", "fix", "write"])
export type QuestionKind = typeof QuestionKind.Type

/** The applied kinds: checked by running something. */
export const APPLIED_KINDS: ReadonlyArray<QuestionKind> = ["predict", "fix", "write"]
export const isApplied = (kind: QuestionKind): boolean => APPLIED_KINDS.includes(kind)

/** How well an objective is known: not asked yet, asked and not yet solid, or solid. */
export const Level = Schema.Literals(["new", "shaky", "solid"])
export type Level = typeof Level.Type

/** Where a subject is: being learnt, stopped for now, or known (the rule said so, and the agent finished it). */
export const SubjectStatus = Schema.Literals(["learning", "paused", "known"])
export type SubjectStatus = typeof SubjectStatus.Type

/**
 * The agent's mark of an answer. `unanswered`: the question was closed without an answer (the user stopped), and counts
 * for nothing. "I don't know" is an answer, marked `wrong`.
 */
export const Mark = Schema.Literals(["correct", "partly", "wrong", "unanswered"])
export type Mark = typeof Mark.Type

/** What the rule still wants of an objective before it is solid (roughly: the level itself is exact). */
export const ObjectiveNeeds = Schema.Struct({
  /** At least this many more correct answers without a hint. */
  answers: Schema.Int,
  /** Of a kind other than these (those it has), while its answers are of too few kinds. */
  other_than: Schema.Array(QuestionKind),
  /** One of them of an applied kind, as the objective lists one and has no applied answer yet. */
  applied: Schema.Boolean,
})
export interface ObjectiveNeeds extends Schema.Schema.Type<typeof ObjectiveNeeds> {}

/** How many of a subject's objectives (not retired) are at each level. */
export const LevelCounts = Schema.Struct({ new: Schema.Int, shaky: Schema.Int, solid: Schema.Int })
export interface LevelCounts extends Schema.Schema.Type<typeof LevelCounts> {}

export const LearningSubject = Schema.Struct({
  id: SubjectId,
  profile_id: ProfileId,
  /** The project it's a part of; null for a subject of no project (HE-135), which is its profile's alone. */
  project_id: Schema.NullOr(ProjectId),
  /** "Roadbook: the language". Unique among the profile's subjects of the project, or among its subjects of no project. */
  name: Schema.String,
  /** What it covers and what for, in the user's words. */
  scope: Schema.String,
  /** A Docs document it refers to (its slug), if it has one. Its guide is the board's own (HE-137, `learning.guide`). */
  guide: Schema.NullOr(Schema.String),
  /**
   * HE-137: when its guide was last published to the board (`guide_publish`); null while it has none. A host on a build
   * from before the board had guides doesn't say.
   */
  guide_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  /** Its thread (`task_type` `learning`); null once that's gone. */
  task_id: Schema.NullOr(TaskId),
  /** The commit its questions were last checked against (a subject of a project's). */
  commit: Schema.NullOr(Schema.String),
  status: SubjectStatus,
  /** When it was last marked known. */
  known_at: Schema.NullOr(Timestamp),
  /** What the agent said of the user's knowledge when it finished the subject (`learning_finish`), or of the last sitting it paused. */
  summary: Schema.NullOr(Schema.String),
  /**
   * HE-134: the model its guide and its questions are built on, by its thread's `learning-builder` subagent, while its
   * thread (on its own model, its task's) talks with the user. Null: the thread's own model builds them too. Claude
   * Code threads only. Absent from older servers.
   */
  build_model: Schema.optional(Schema.NullOr(Schema.String)),
  /**
   * HE-138: other projects of its profile whose repositories its thread reads too (a subject of no project's examples,
   * say), in the order they were given; none by default. Absent from older servers.
   */
  projects: Schema.optional(Schema.Array(ProjectId)),
  created_at: Timestamp,
  updated_at: Timestamp,
  /** Worked out: its objectives' levels, and when its last question was asked. */
  levels: LevelCounts,
  last_asked_at: Schema.NullOr(Timestamp),
})
export interface LearningSubject extends Schema.Schema.Type<typeof LearningSubject> {}

export const LearningObjective = Schema.Struct({
  id: ObjectiveId,
  subject_id: SubjectId,
  /** Its id as the user and the agent say it, `O<number>`: never changed and never used again in the subject. */
  number: Schema.Int,
  /** One thing the user can do, starting with a verb. */
  text: Schema.String,
  /** A core objective has to be solid for the subject to be known; an extra one doesn't. */
  core: Schema.Boolean,
  /**
   * Where it is in the code: files, symbols, lines, as text (`crates/ir/src/hash.rs:40`, `` `Machine::hash` ``). For a
   * subject of no project, where it is in its sources: the guide's page, a link.
   */
  refs: Schema.Array(Schema.String),
  /** The kinds of question that can test it. */
  kinds: Schema.Array(QuestionKind),
  /** The command that checks an applied answer for it ("Checked with"); null when only reading does. */
  check: Schema.NullOr(Schema.String),
  /** Taken out of the subject: kept, with its questions, and left out of its levels. */
  retired: Schema.Boolean,
  created_at: Timestamp,
  updated_at: Timestamp,
  /** Worked out by the rule: its level, the answers that count towards it, and what it still needs (null once solid). */
  level: Level,
  counting: Schema.Array(QuestionId),
  needs: Schema.NullOr(ObjectiveNeeds),
})
export interface LearningObjective extends Schema.Schema.Type<typeof LearningObjective> {}

export const QuizQuestion = Schema.Struct({
  id: QuestionId,
  subject_id: SubjectId,
  /** `Q<number>`, in the order asked. */
  number: Schema.Int,
  /** The objectives it was prepared to test (the first is the one it was chosen for). */
  objectives: Schema.Array(ObjectiveId),
  kind: QuestionKind,
  /** The subject's final task, across its core objectives. */
  final: Schema.Boolean,
  /** The question as asked (Markdown). */
  prompt: Schema.String,
  /** A Pick question's options, in the order shown. */
  options: Schema.NullOr(Schema.Array(Schema.String)),
  /** A code question's starter code, and its language. */
  starter: Schema.NullOr(Schema.String),
  language: Schema.NullOr(Schema.String),
  /** The answer the agent established before asking, and the command that checks one. Null to a client until it's marked. */
  expected: Schema.NullOr(Schema.String),
  check: Schema.NullOr(Schema.String),
  /** The commit it was made from. */
  commit: Schema.NullOr(Schema.String),
  /** The board question in its thread that asked it, so the card and the record find each other. */
  request_id: Schema.NullOr(Schema.String),
  asked_at: Timestamp,
  answer: Schema.NullOr(Schema.String),
  answered_at: Schema.NullOr(Timestamp),
  mark: Schema.NullOr(Mark),
  /** The user had a hint before answering: a correct answer then counts for nothing. */
  hinted: Schema.Boolean,
  feedback: Schema.NullOr(Schema.String),
  marked_at: Schema.NullOr(Timestamp),
})
export interface QuizQuestion extends Schema.Schema.Type<typeof QuizQuestion> {}

/** A subject with its objectives and questions (oldest first), as `learning.subject` gives it. */
export const LearningSubjectDetail = Schema.Struct({
  subject: LearningSubject,
  objectives: Schema.Array(LearningObjective),
  questions: Schema.Array(QuizQuestion),
  /** Whether the rule says it's known: every core objective solid, and the final task passed after they were. */
  known: Schema.Boolean,
  /** The final task that passed, if one has. */
  final: Schema.NullOr(QuestionId),
})
export interface LearningSubjectDetail extends Schema.Schema.Type<typeof LearningSubjectDetail> {}

/** HE-138: the most other projects a subject's thread reads. */
export const SUBJECT_PROJECTS_MAX = 8

/**
 * What `learning.create` takes: the subject, which its thread starts on. Of a project (`project_id`), or of no project
 * (HE-135): then `profile_id` says whose it is.
 */
export const NewSubject = Schema.Struct({
  project_id: Schema.optional(Schema.NullOr(ProjectId)),
  /** The profile of a subject of no project. With a project, the project's own (any other is refused). */
  profile_id: Schema.optional(ProfileId),
  name: Schema.String,
  /** What it should cover and what for. Default "". */
  scope: Schema.optional(Schema.String),
  /** A Docs document to work from (its slug): what its guide and its questions may refer to. */
  guide: Schema.optional(Schema.NullOr(Schema.String)),
  /** HE-134: the model its thread talks with the user on; unset or blank is its project's, then its profile's, then the host's. */
  model: Schema.optional(Schema.NullOr(Schema.String)),
  /** HE-134: the model its guide and questions are built on (`LearningSubject.build_model`); unset or blank is the thread's own. */
  build_model: Schema.optional(Schema.NullOr(Schema.String)),
  /** HE-138: its thread's effort; unset or null is the host's default. */
  effort: Schema.optional(Schema.NullOr(Effort)),
  /**
   * HE-138: other projects of its profile its thread reads (`LearningSubject.projects`): not archived, and not its own
   * project. Optional; at most `SUBJECT_PROJECTS_MAX`.
   */
  projects: Schema.optional(Schema.Array(ProjectId)),
})
export interface NewSubject extends Schema.Schema.Type<typeof NewSubject> {}

/** What `learning.update` takes: each field optional. `known` only when the rule says it is. */
export const SubjectPatch = Schema.Struct({
  name: Schema.optional(Schema.String),
  scope: Schema.optional(Schema.String),
  guide: Schema.optional(Schema.NullOr(Schema.String)),
  status: Schema.optional(SubjectStatus),
  commit: Schema.optional(Schema.NullOr(Schema.String)),
  /** HE-134: null or blank is the thread's own model. Its thread's next run builds with it. (The thread's own model is its task's: `tasks.update`.) */
  build_model: Schema.optional(Schema.NullOr(Schema.String)),
})
export interface SubjectPatch extends Schema.Schema.Type<typeof SubjectPatch> {}

// ---- the question card -----------------------------------------------------------------------------------------

/**
 * A quiz question in its thread is a board question (a `question` request, as `request_user_input` opens) whose
 * `metadata[QUIZ_METADATA]` is a `QuizCard`, so the thread draws it as the question card. The question's text is the
 * request's one question. Never the answer key: that stays in `learning_questions`.
 */
export const QUIZ_METADATA = "quiz"

export const QuizCard = Schema.Struct({
  subject_id: SubjectId,
  question_id: QuestionId,
  number: Schema.Int,
  kind: QuestionKind,
  /** The objectives it tests, as `O<number>`. */
  objectives: Schema.Array(Schema.String),
  final: Schema.Boolean,
  options: Schema.NullOr(Schema.Array(Schema.String)),
  starter: Schema.NullOr(Schema.String),
  language: Schema.NullOr(Schema.String),
  /** HE-128: the hint the agent gave for it (`quiz_hint`), on the card opened again with it. */
  hint: Schema.optionalKey(Schema.String),
})
export interface QuizCard extends Schema.Schema.Type<typeof QuizCard> {}

/**
 * The card's question's last two options, after a Pick question's own (HE-128): asking for a hint (the agent gives one
 * and opens the card again with it, `quiz_hint`; the answer then counts as hinted) and "I don't know" (an answer, marked wrong). A Pick option can't be
 * either.
 */
export const QUIZ_HINT = "Hint"
export const QUIZ_DONT_KNOW = "I don't know"

const decodeCard = Schema.decodeUnknownOption(QuizCard)

/** The quiz card a request's metadata holds, if it is one. */
export const quizCardOf = (request: { readonly metadata?: Readonly<Record<string, unknown>> | undefined }): QuizCard | null =>
  Option.getOrNull(decodeCard(request.metadata?.[QUIZ_METADATA]))

// ---- the answer key in a thread ----------------------------------------------------------------------------------

/**
 * HE-128: the learning tools' arguments that are an answer key (`quiz_ask`'s `expected` and `check`, `quiz_mark`'s
 * corrected `expected`, and HE-134's `quiz_prepare`'s, a builder's question handed to the board). A thread keeps the
 * agent's calls of them without these, for every agent (Claude, Codex, ACP) and for a subagent's calls as for its
 * own, so what a client is sent of a thread never holds an open question's answer: the record (`learning_questions`,
 * `learning_prepared`) does.
 */
const KEYED_ARGUMENTS: Readonly<Record<string, ReadonlyArray<string>>> = {
  quiz_ask: ["expected", "check"],
  // HE-134: a question the subject's builder hands to the board.
  quiz_prepare: ["expected", "check"],
  quiz_mark: ["expected"],
}

/** The learning tool whose result lists questions with their answer keys. */
const KEYED_RESULT = "learning_get"

/** Whether a tool call (its name and server, as a thread keeps them) is one of the learning tools that hold an answer key. */
export const holdsAnswerKey = (call: { readonly name: string; readonly server?: string | undefined }): boolean =>
  (call.server === undefined || call.server === "huntaway") && (call.name in KEYED_ARGUMENTS || call.name === KEYED_RESULT)

/** A learning tool's input without its answer key (any other's as it is). */
export const keylessInput = (call: { readonly name: string }, input: unknown): unknown => {
  const keyed = KEYED_ARGUMENTS[call.name]
  if (keyed === undefined || typeof input !== "object" || input === null || Array.isArray(input)) return input
  return Object.fromEntries(Object.entries(input).filter(([k]) => !keyed.includes(k)))
}

const JsonText = Schema.fromJsonString(Schema.Unknown)
const KeyedBrief = Schema.Struct({ questions: Schema.Array(Schema.Record(Schema.String, Schema.Unknown)) })

/** What a `learning_get` result is shown as when it can't be read (cut short, say). */
export const KEYLESS_BRIEF = "[the subject's record, with its answer keys: not kept in the thread]"

/** `learning_get`'s result text with its questions' `expected` and `check` null (any other's as it is). */
export const keylessResult = (call: { readonly name: string }, content: string): string => {
  if (call.name !== KEYED_RESULT) return content
  const value = Option.getOrUndefined(Schema.decodeOption(JsonText)(content))
  const isBrief = Schema.is(KeyedBrief)
  if (typeof value !== "object" || value === null || Array.isArray(value) || !isBrief(value)) return KEYLESS_BRIEF
  const questions = value.questions.map((q) => ({ ...q, expected: null, check: null }))
  return Option.getOrElse(Schema.encodeUnknownOption(JsonText)({ ...value, questions }), () => KEYLESS_BRIEF)
}
