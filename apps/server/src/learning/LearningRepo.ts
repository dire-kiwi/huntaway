import { Context, Effect, Layer, Schema } from "effect"
import { Mark, ObjectiveId, ProfileId, ProjectId, QuestionId, QuestionKind, SubjectId, SubjectStatus, TaskId, Timestamp } from "@huntaway/contracts"
import type { LearningObjective, LearningSubject, QuizQuestion } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, JsonColumn, NullableJsonColumn, rowsOf } from "../platform/columns.ts"

export type StoredSubject = Omit<LearningSubject, "levels" | "last_asked_at">
export type StoredObjective = Omit<LearningObjective, "level" | "counting" | "needs">

const Text = Schema.NullOr(Schema.String)
const Time = Schema.NullOr(Timestamp)

const SubjectRow = Schema.Struct({
  id: SubjectId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  scope: Schema.String,
  guide: Text,
  guide_at: Time,
  task_id: Schema.NullOr(TaskId),
  commit: Text,
  status: SubjectStatus,
  known_at: Time,
  summary: Text,
  build_model: Text,
  projects: JsonColumn(Schema.Array(ProjectId), []),
  created_at: Timestamp,
  updated_at: Timestamp,
})

const ObjectiveRow = Schema.Struct({
  id: ObjectiveId,
  subject_id: SubjectId,
  number: Schema.Int,
  text: Schema.String,
  core: Bit,
  refs: JsonColumn(Schema.Array(Schema.String), []),
  kinds: JsonColumn(Schema.Array(QuestionKind), []),
  check: Text,
  retired: Bit,
  created_at: Timestamp,
  updated_at: Timestamp,
})

const SharedQuestion = {
  subject_id: SubjectId,
  number: Schema.Int,
  objectives: JsonColumn(Schema.Array(ObjectiveId), []),
  kind: QuestionKind,
  final: Bit,
  prompt: Schema.String,
  options: NullableJsonColumn(Schema.Array(Schema.String)),
  starter: Text,
  language: Text,
  check: Text,
  commit: Text,
}

const QuestionRow = Schema.Struct({
  id: QuestionId,
  ...SharedQuestion,
  expected: Text,
  request_id: Text,
  asked_at: Timestamp,
  answer: Text,
  answered_at: Time,
  mark: Schema.NullOr(Mark),
  hinted: Bit,
  feedback: Text,
  marked_at: Time,
})

const PreparedRow = Schema.Struct({
  id: Schema.String,
  ...SharedQuestion,
  expected: Schema.String,
  question_id: Schema.NullOr(QuestionId),
  created_at: Timestamp,
})
export interface PreparedQuestion extends Schema.Schema.Type<typeof PreparedRow> {}
export type NewPreparedRow = Omit<PreparedQuestion, "number" | "question_id" | "created_at">

const first = <A>(found: Effect.Effect<ReadonlyArray<A>>) => Effect.map(found, (list) => list[0] ?? null)
const subjectRows = rowsOf(SubjectRow)
const objectiveRows = rowsOf(ObjectiveRow)
const questionRows = rowsOf(QuestionRow)
const preparedRows = rowsOf(PreparedRow)

const SELECT_SUBJECT = `SELECT s.id, s.profile_id, s.project_id, s.name, s.scope, s.guide, s.guide_at, t.id AS task_id, s.commit_sha AS "commit",
  s.status, s.known_at, s.summary, s.build_model, s.projects, s.created_at, s.updated_at
FROM learning_subjects s LEFT JOIN tasks t ON t.id = s.task_id`
const SELECT_OBJECTIVE = `SELECT id, subject_id, number, text, core, refs, kinds, check_command AS "check", retired, created_at, updated_at FROM learning_objectives`
const SELECT_QUESTION = `SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS "check", commit_sha AS "commit", request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at FROM learning_questions`
const SELECT_PREPARED = `SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS "check", commit_sha AS "commit", question_id, created_at FROM learning_prepared`

export interface NewSubjectRow {
  readonly id: SubjectId
  readonly profile_id: ProfileId
  readonly project_id: ProjectId | null
  readonly name: string
  readonly scope: string
  readonly guide: string | null
  readonly task_id: TaskId
  readonly build_model: string | null
  readonly projects: ReadonlyArray<ProjectId>
}

export interface SubjectColumns {
  readonly name?: string | undefined
  readonly scope?: string | undefined
  readonly guide?: string | null | undefined
  readonly guide_at?: Timestamp | null | undefined
  readonly commit?: string | null | undefined
  readonly status?: LearningSubject["status"] | undefined
  readonly known_at?: Timestamp | null | undefined
  readonly summary?: string | null | undefined
  readonly build_model?: string | null | undefined
}

export type NewObjectiveRow = Omit<StoredObjective, "number" | "created_at" | "updated_at"> & { readonly number?: number | undefined }
export type ObjectiveColumns = Partial<Pick<StoredObjective, "text" | "core" | "refs" | "kinds" | "check" | "retired">>
export type NewQuestionRow = Omit<QuizQuestion, "number" | "asked_at" | "answer" | "answered_at" | "mark" | "hinted" | "feedback" | "marked_at"> & {
  readonly expected: string
}
export type QuestionColumns = Partial<Pick<QuizQuestion, "answer" | "answered_at" | "mark" | "hinted" | "feedback" | "marked_at" | "expected" | "request_id">>

export class LearningRepo extends Context.Service<LearningRepo>()("huntaway-server/learning/LearningRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const subject = sql.literal(SELECT_SUBJECT)
    const objective = sql.literal(SELECT_OBJECTIVE)
    const question = sql.literal(SELECT_QUESTION)
    const preparedSelect = sql.literal(SELECT_PREPARED)

    const insertNumbered = <A>(table: string, subjectId: SubjectId, raw: Record<string, unknown>, readBack: Effect.Effect<A | null>, number?: number) =>
      Effect.gen(function* () {
        const values = yield* encodeColumns(raw)
        const tbl = sql.literal(table)
        const next = yield* sql<{ readonly n: number }>`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM ${tbl} WHERE subject_id = ${subjectId}`
        yield* sql`INSERT INTO ${tbl} ${sql.insert({ ...values, number: number ?? next[0]?.n ?? 1 })}`
        const made = yield* readBack
        return made === null ? yield* Effect.die(new Error(`the ${table} row is gone`)) : made
      }).pipe(Effect.orDie)

    const subjects = (of: { readonly project: ProjectId } | { readonly profile: ProfileId; readonly alone?: boolean | undefined }) =>
      subjectRows(
        "project" in of
          ? sql`${subject} WHERE s.project_id = ${of.project} ORDER BY s.created_at, s.rowid`
          : of.alone === true
            ? sql`${subject} WHERE s.profile_id = ${of.profile} AND s.project_id IS NULL ORDER BY s.created_at, s.rowid`
            : sql`${subject} WHERE s.profile_id = ${of.profile} ORDER BY s.created_at, s.rowid`,
      )

    const insertSubject = (row: NewSubjectRow, now: Timestamp) =>
      encodeColumns({ ...row, created_at: now, updated_at: now }).pipe(
        Effect.flatMap((v) => sql`INSERT INTO learning_subjects ${sql.insert(v)}`),
        Effect.asVoid,
        Effect.orDie,
      )

    const updateSubject = (id: SubjectId, { commit, ...rest }: SubjectColumns, now: Timestamp) =>
      encodeColumns({ ...rest, commit_sha: commit, updated_at: now }).pipe(
        Effect.flatMap((v) => sql`UPDATE learning_subjects SET ${sql.update(v)} WHERE id = ${id}`),
        Effect.asVoid,
        Effect.orDie,
      )

    const deleteSubject = (id: SubjectId) =>
      sql`UPDATE tasks SET learning_subject_id = NULL WHERE learning_subject_id = ${id}`.pipe(
        Effect.andThen(sql`DELETE FROM learning_subjects WHERE id = ${id}`),
        Effect.asVoid,
        Effect.orDie,
      )

    const objectives = (ids: ReadonlyArray<SubjectId>) =>
      ids.length === 0
        ? Effect.succeed<ReadonlyArray<StoredObjective>>([])
        : objectiveRows(sql`${objective} WHERE ${sql.in("subject_id", ids)} ORDER BY subject_id, number`)

    const questions = (ids: ReadonlyArray<SubjectId>) =>
      ids.length === 0
        ? Effect.succeed<ReadonlyArray<QuizQuestion>>([])
        : questionRows(sql`${question} WHERE ${sql.in("subject_id", ids)} ORDER BY subject_id, number`)

    const insertObjective = ({ check, number, ...row }: NewObjectiveRow, now: Timestamp) =>
      insertNumbered(
        "learning_objectives",
        row.subject_id,
        { ...row, check_command: check, created_at: now, updated_at: now },
        first(objectiveRows(sql`${objective} WHERE id = ${row.id}`)),
        number,
      )

    const updateObjective = (id: ObjectiveId, { check, ...rest }: ObjectiveColumns, now: Timestamp) =>
      encodeColumns({ ...rest, check_command: check, updated_at: now }).pipe(
        Effect.flatMap((v) => sql`UPDATE learning_objectives SET ${sql.update(v)} WHERE id = ${id}`),
        Effect.asVoid,
        Effect.orDie,
      )

    const insertQuestion = ({ check, commit, ...row }: NewQuestionRow, now: Timestamp) =>
      insertNumbered(
        "learning_questions",
        row.subject_id,
        { ...row, check_command: check, commit_sha: commit, asked_at: now },
        first(questionRows(sql`${question} WHERE id = ${row.id}`)),
      )

    const updateQuestion = (id: QuestionId, columns: QuestionColumns) =>
      encodeColumns(columns).pipe(
        Effect.flatMap((v) =>
          Object.keys(v).length === 0 ? Effect.void : Effect.asVoid(sql`UPDATE learning_questions SET ${sql.update(v)} WHERE id = ${id}`),
        ),
        Effect.orDie,
      )

    const insertPrepared = ({ check, commit, ...row }: NewPreparedRow, now: Timestamp) =>
      insertNumbered(
        "learning_prepared",
        row.subject_id,
        { ...row, check_command: check, commit_sha: commit, created_at: now },
        first(preparedRows(sql`${preparedSelect} WHERE id = ${row.id}`)),
      )

    return {
      subjects,
      subject: (id: SubjectId) => first(subjectRows(sql`${subject} WHERE s.id = ${id}`)),
      byName: (profile: ProfileId, project: ProjectId | null, name: string) =>
        first(subjectRows(sql`${subject} WHERE s.profile_id = ${profile} AND s.project_id IS ${project} AND s.name = ${name.trim()} COLLATE NOCASE`)),
      ofThread: (task: TaskId) => first(subjectRows(sql`${subject} WHERE s.task_id = ${task}`)),
      insertSubject,
      updateSubject,
      deleteSubject,
      objectives,
      questions,
      insertObjective,
      updateObjective,
      question: (id: QuestionId) => first(questionRows(sql`${question} WHERE id = ${id}`)),
      insertQuestion,
      updateQuestion,
      prepared: (id: SubjectId) => preparedRows(sql`${preparedSelect} WHERE subject_id = ${id} ORDER BY number`),
      insertPrepared,
      askedPrepared: (id: string, asked: QuestionId) =>
        sql`UPDATE learning_prepared SET question_id = ${asked} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
    }
  }),
}) {
  static readonly layer = Layer.effect(LearningRepo, LearningRepo.make)
}
