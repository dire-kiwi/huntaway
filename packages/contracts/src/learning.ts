import { Option, Schema } from "effect"
import { ObjectiveId, ProfileId, ProjectId, QuestionId, SubjectId, TaskId } from "./ids.ts"
import { NullStr, OptKeyStr, OptNullStr, OptStr, StrArr, UnknownRec } from "./schema.ts"
import { Effort } from "./task.ts"
import { Timestamp } from "./time.ts"

export const QuestionKind = Schema.Literals(["pick", "find", "read", "explain", "predict", "fix", "write"])
export type QuestionKind = typeof QuestionKind.Type

const APPLIED_KINDS: ReadonlySet<QuestionKind> = new Set(["predict", "fix", "write"])
export const isApplied = (kind: QuestionKind): boolean => APPLIED_KINDS.has(kind)

export const Level = Schema.Literals(["new", "shaky", "solid"])
export type Level = typeof Level.Type

export const SubjectStatus = Schema.Literals(["learning", "paused", "known"])
export type SubjectStatus = typeof SubjectStatus.Type

export const Mark = Schema.Literals(["correct", "partly", "wrong", "unanswered"])
export type Mark = typeof Mark.Type

export const ObjectiveNeeds = Schema.Struct({ answers: Schema.Int, other_than: Schema.Array(QuestionKind), applied: Schema.Boolean })
export interface ObjectiveNeeds extends Schema.Schema.Type<typeof ObjectiveNeeds> {}

export const LevelCounts = Schema.Struct({ new: Schema.Int, shaky: Schema.Int, solid: Schema.Int })
export interface LevelCounts extends Schema.Schema.Type<typeof LevelCounts> {}

export const LearningSubject = Schema.Struct({
  id: SubjectId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  scope: Schema.String,
  guide: NullStr,
  guide_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  task_id: Schema.NullOr(TaskId),
  commit: NullStr,
  status: SubjectStatus,
  known_at: Schema.NullOr(Timestamp),
  summary: NullStr,
  build_model: OptNullStr,
  projects: Schema.optional(Schema.Array(ProjectId)),
  created_at: Timestamp,
  updated_at: Timestamp,
  levels: LevelCounts,
  last_asked_at: Schema.NullOr(Timestamp),
})
export interface LearningSubject extends Schema.Schema.Type<typeof LearningSubject> {}

export const LearningObjective = Schema.Struct({
  id: ObjectiveId,
  subject_id: SubjectId,
  number: Schema.Int,
  text: Schema.String,
  core: Schema.Boolean,
  refs: StrArr,
  kinds: Schema.Array(QuestionKind),
  check: NullStr,
  retired: Schema.Boolean,
  created_at: Timestamp,
  updated_at: Timestamp,
  level: Level,
  counting: Schema.Array(QuestionId),
  needs: Schema.NullOr(ObjectiveNeeds),
})
export interface LearningObjective extends Schema.Schema.Type<typeof LearningObjective> {}

export const QuizQuestion = Schema.Struct({
  id: QuestionId,
  subject_id: SubjectId,
  number: Schema.Int,
  objectives: Schema.Array(ObjectiveId),
  kind: QuestionKind,
  final: Schema.Boolean,
  prompt: Schema.String,
  options: Schema.NullOr(StrArr),
  starter: NullStr,
  language: NullStr,
  expected: NullStr,
  check: NullStr,
  commit: NullStr,
  request_id: NullStr,
  asked_at: Timestamp,
  answer: NullStr,
  answered_at: Schema.NullOr(Timestamp),
  mark: Schema.NullOr(Mark),
  hinted: Schema.Boolean,
  feedback: NullStr,
  marked_at: Schema.NullOr(Timestamp),
})
export interface QuizQuestion extends Schema.Schema.Type<typeof QuizQuestion> {}

export const LearningSubjectDetail = Schema.Struct({
  subject: LearningSubject,
  objectives: Schema.Array(LearningObjective),
  questions: Schema.Array(QuizQuestion),
  known: Schema.Boolean,
  final: Schema.NullOr(QuestionId),
})
export interface LearningSubjectDetail extends Schema.Schema.Type<typeof LearningSubjectDetail> {}

export const SUBJECT_PROJECTS_MAX = 8

export const NewSubject = Schema.Struct({
  project_id: Schema.optional(Schema.NullOr(ProjectId)),
  profile_id: Schema.optional(ProfileId),
  name: Schema.String,
  scope: OptStr,
  guide: OptNullStr,
  model: OptNullStr,
  build_model: OptNullStr,
  effort: Schema.optional(Schema.NullOr(Effort)),
  projects: Schema.optional(Schema.Array(ProjectId)),
})
export interface NewSubject extends Schema.Schema.Type<typeof NewSubject> {}

export const SubjectPatch = Schema.Struct({
  name: OptStr,
  scope: OptStr,
  guide: OptNullStr,
  status: Schema.optional(SubjectStatus),
  commit: OptNullStr,
  build_model: OptNullStr,
})
export interface SubjectPatch extends Schema.Schema.Type<typeof SubjectPatch> {}

export const QUIZ_METADATA = "quiz"
export const QUIZ_HINT = "Hint"
export const QUIZ_DONT_KNOW = "I don't know"

export const QuizCard = Schema.Struct({
  subject_id: SubjectId,
  question_id: QuestionId,
  number: Schema.Int,
  kind: QuestionKind,
  objectives: StrArr,
  final: Schema.Boolean,
  options: Schema.NullOr(StrArr),
  starter: NullStr,
  language: NullStr,
  hint: OptKeyStr,
})
export interface QuizCard extends Schema.Schema.Type<typeof QuizCard> {}

const decodeCard = Schema.decodeUnknownOption(QuizCard)

export const quizCardOf = (request: { readonly metadata?: Readonly<Record<string, unknown>> | undefined }): QuizCard | null =>
  Option.getOrNull(decodeCard(request.metadata?.[QUIZ_METADATA]))

const KEYED_ARGUMENTS: Readonly<Record<string, ReadonlyArray<string>>> = {
  quiz_ask: ["expected", "check"],
  quiz_prepare: ["expected", "check"],
  quiz_mark: ["expected"],
}
const KEYED_RESULT = "learning_get"

export const holdsAnswerKey = (call: { readonly name: string; readonly server?: string | undefined }): boolean =>
  (call.server === undefined || call.server === "huntaway") && (call.name in KEYED_ARGUMENTS || call.name === KEYED_RESULT)

export const keylessInput = (call: { readonly name: string }, input: unknown): unknown => {
  const keyed = KEYED_ARGUMENTS[call.name]
  if (keyed === undefined || typeof input !== "object" || input === null || Array.isArray(input)) return input
  return Object.fromEntries(Object.entries(input).filter(([k]) => !keyed.includes(k)))
}

const JsonText = Schema.fromJsonString(Schema.Unknown)
const KeyedBrief = Schema.Struct({ questions: Schema.Array(UnknownRec) })
const KEYLESS_BRIEF = "[the subject's record, with its answer keys: not kept in the thread]"

export const keylessResult = (call: { readonly name: string }, content: string): string => {
  if (call.name !== KEYED_RESULT) return content
  const value = Option.getOrUndefined(Schema.decodeOption(JsonText)(content))
  if (typeof value !== "object" || value === null || Array.isArray(value) || !Schema.is(KeyedBrief)(value)) return KEYLESS_BRIEF
  const questions = value.questions.map((q) => ({ ...q, expected: null, check: null }))
  return Option.getOrElse(Schema.encodeUnknownOption(JsonText)({ ...value, questions }), () => KEYLESS_BRIEF)
}
