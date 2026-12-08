import { Context, Effect, Layer, Schema } from "effect"
import { Mark, ObjectiveId, ProfileId, ProjectId, QuestionId, QuestionKind, SubjectId, SubjectStatus, TaskId, Timestamp } from "@huntaway/contracts"
import type { LearningObjective, LearningSubject, QuizQuestion } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, JsonColumn, NullableJsonColumn, rowsOf } from "../platform/columns.ts"

// The learning tables (HE-127, docs/plan/16-learning.md): `learning_subjects`, `learning_objectives`,
// `learning_questions` and (HE-134) `learning_prepared`, and `tasks.learning_subject_id`. Single statements; `SqlError` and `SchemaError` are defects.
// Nothing here waits: no process, network, file system or sleep. A question is read whole, its answer key with it: what
// a client is sent is the service's to decide (`clientQuestion`).

/** A subject as stored, without what is worked out from its objectives and questions. */
export type StoredSubject = Omit<LearningSubject, "levels" | "last_asked_at">
/** An objective as stored, without its level. */
export type StoredObjective = Omit<LearningObjective, "level" | "counting" | "needs">

const Text = Schema.NullOr(Schema.String)
const Time = Schema.NullOr(Timestamp)

const SubjectRow = Schema.Struct({
  id: SubjectId,
  profile_id: ProfileId,
  /** HE-135: null for a subject of no project. */
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  scope: Schema.String,
  guide: Text,
  guide_at: Time,
  /** Its thread, while that is there. */
  task_id: Schema.NullOr(TaskId),
  commit: Text,
  status: SubjectStatus,
  known_at: Time,
  summary: Text,
  build_model: Text,
  /** HE-138: other projects its thread reads. */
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

const QuestionRow = Schema.Struct({
  id: QuestionId,
  subject_id: SubjectId,
  number: Schema.Int,
  objectives: JsonColumn(Schema.Array(ObjectiveId), []),
  kind: QuestionKind,
  final: Bit,
  prompt: Schema.String,
  options: NullableJsonColumn(Schema.Array(Schema.String)),
  starter: Text,
  language: Text,
  expected: Schema.NullOr(Schema.String),
  check: Text,
  commit: Text,
  request_id: Text,
  asked_at: Timestamp,
  answer: Text,
  answered_at: Time,
  mark: Schema.NullOr(Mark),
  hinted: Bit,
  feedback: Text,
  marked_at: Time,
})

/** HE-134: a question its subject's builder prepared (`quiz_prepare`), with its answer key: asked once `question_id` says which it became. */
const PreparedRow = Schema.Struct({
  id: Schema.String,
  subject_id: SubjectId,
  number: Schema.Int,
  objectives: JsonColumn(Schema.Array(ObjectiveId), []),
  kind: QuestionKind,
  final: Bit,
  prompt: Schema.String,
  options: NullableJsonColumn(Schema.Array(Schema.String)),
  starter: Text,
  language: Text,
  expected: Schema.String,
  check: Text,
  commit: Text,
  question_id: Schema.NullOr(QuestionId),
  created_at: Timestamp,
})
export interface PreparedQuestion extends Schema.Schema.Type<typeof PreparedRow> {}

/** A prepared question's row, as handed over: numbered (`P<n>`) after the subject's others. */
export type NewPreparedRow = Omit<PreparedQuestion, "number" | "question_id" | "created_at">

const first = <A>(found: Effect.Effect<ReadonlyArray<A>>) => Effect.map(found, (list) => list[0] ?? null)
const subjectRows = rowsOf(SubjectRow)
const objectiveRows = rowsOf(ObjectiveRow)
const questionRows = rowsOf(QuestionRow)
const preparedRows = rowsOf(PreparedRow)

// The columns whose names differ from the wire's: `commit` and `check` are SQL keywords.
const SELECT_SUBJECT = `SELECT s.id, s.profile_id, s.project_id, s.name, s.scope, s.guide, s.guide_at, t.id AS task_id, s.commit_sha AS "commit",
  s.status, s.known_at, s.summary, s.build_model, s.projects, s.created_at, s.updated_at
FROM learning_subjects s LEFT JOIN tasks t ON t.id = s.task_id`
const SELECT_OBJECTIVE = `SELECT id, subject_id, number, text, core, refs, kinds, check_command AS "check", retired, created_at, updated_at
FROM learning_objectives`
const SELECT_QUESTION = `SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS "check", commit_sha AS "commit", request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at
FROM learning_questions`

const SELECT_PREPARED = `SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS "check", commit_sha AS "commit", question_id, created_at
FROM learning_prepared`

/** A new subject's row. */
export interface NewSubjectRow {
  readonly id: SubjectId
  readonly profile_id: ProfileId
  readonly project_id: ProjectId | null
  readonly name: string
  readonly scope: string
  readonly guide: string | null
  readonly task_id: TaskId
  /** HE-134: the model its guide and questions are built on; null for its thread's own. */
  readonly build_model: string | null
  /** HE-138: other projects its thread reads. */
  readonly projects: ReadonlyArray<ProjectId>
}

/** What a change to a subject writes; what is left out stays. */
export interface SubjectColumns {
  readonly name?: string | undefined
  readonly scope?: string | undefined
  readonly guide?: string | null | undefined
  /** HE-137: when its guide was last published to the board. */
  readonly guide_at?: Timestamp | null | undefined
  readonly commit?: string | null | undefined
  readonly status?: LearningSubject["status"] | undefined
  readonly known_at?: Timestamp | null | undefined
  readonly summary?: string | null | undefined
  readonly build_model?: string | null | undefined
}

/** A new objective's row: numbered after the subject's others (`O<n>`, never reused), or with the free number it's given. */
export type NewObjectiveRow = Omit<StoredObjective, "number" | "created_at" | "updated_at"> & { readonly number?: number | undefined }

/** What a change to an objective writes: what is left out stays. */
export type ObjectiveColumns = Partial<Pick<StoredObjective, "text" | "core" | "refs" | "kinds" | "check" | "retired">>

/** A new question's row, as asked: numbered after the subject's others. */
export type NewQuestionRow = Omit<QuizQuestion, "number" | "asked_at" | "answer" | "answered_at" | "mark" | "hinted" | "feedback" | "marked_at"> & {
  readonly expected: string
}

/** What a change to a question writes (its answer and mark): what is left out stays. */
export type QuestionColumns = Partial<Pick<QuizQuestion, "answer" | "answered_at" | "mark" | "hinted" | "feedback" | "marked_at" | "expected" | "request_id">>

export interface LearningRepoShape {
  /** A project's subjects, a profile's (its projects' and those of no project), or only a profile's of no project (`alone`), oldest first. */
  readonly subjects: (
    of: { readonly project: ProjectId } | { readonly profile: ProfileId; readonly alone?: boolean | undefined },
  ) => Effect.Effect<ReadonlyArray<StoredSubject>>
  readonly subject: (id: SubjectId) => Effect.Effect<StoredSubject | null>
  /** A profile's subject of a project by its name, in any case; with no project, its subject of none by that name. */
  readonly byName: (profile: ProfileId, project: ProjectId | null, name: string) => Effect.Effect<StoredSubject | null>
  /** The subject whose thread `task` is. */
  readonly ofThread: (task: TaskId) => Effect.Effect<StoredSubject | null>
  readonly insertSubject: (row: NewSubjectRow, now: Timestamp) => Effect.Effect<void>
  /** Writes `columns`, and `updated_at`. */
  readonly updateSubject: (id: SubjectId, columns: SubjectColumns, now: Timestamp) => Effect.Effect<void>
  /** Deletes a subject with its objectives and questions. */
  readonly deleteSubject: (id: SubjectId) => Effect.Effect<void>
  /** The objectives of these subjects, in their numbers' order. */
  readonly objectives: (subjects: ReadonlyArray<SubjectId>) => Effect.Effect<ReadonlyArray<StoredObjective>>
  /** The questions of these subjects, in the order asked, each with its answer key. */
  readonly questions: (subjects: ReadonlyArray<SubjectId>) => Effect.Effect<ReadonlyArray<QuizQuestion>>
  /**
   * Adds an objective, numbered after the subject's others (or with `row.number`, which the caller has found free); in
   * the caller's transaction, so two don't take one number.
   */
  readonly insertObjective: (row: NewObjectiveRow, now: Timestamp) => Effect.Effect<StoredObjective>
  /** Writes `columns`, and `updated_at`. */
  readonly updateObjective: (id: ObjectiveId, columns: ObjectiveColumns, now: Timestamp) => Effect.Effect<void>
  /** A question, with its answer key. */
  readonly question: (id: QuestionId) => Effect.Effect<QuizQuestion | null>
  /** Adds a question as it is asked, numbered after the subject's others; in the caller's transaction too. */
  readonly insertQuestion: (row: NewQuestionRow, now: Timestamp) => Effect.Effect<QuizQuestion>
  readonly updateQuestion: (id: QuestionId, columns: QuestionColumns) => Effect.Effect<void>
  /** HE-134: a subject's prepared questions, in the order prepared, each with its answer key; those asked too. */
  readonly prepared: (subject: SubjectId) => Effect.Effect<ReadonlyArray<PreparedQuestion>>
  /** HE-134: adds a prepared question, numbered after the subject's others (asked ones too); in the caller's transaction. */
  readonly insertPrepared: (row: NewPreparedRow, now: Timestamp) => Effect.Effect<PreparedQuestion>
  /** HE-134: a prepared question was asked, as `question`. */
  readonly askedPrepared: (id: string, question: QuestionId) => Effect.Effect<void>
}

/** The repository of learning subjects, their objectives and their questions. */
export class LearningRepo extends Context.Service<LearningRepo, LearningRepoShape>()("huntaway-server/learning/LearningRepo") {
  static readonly layer = Layer.effect(
    LearningRepo,
    Effect.gen(function* () {
      const { sql } = yield* Db
      const subject = sql.literal(SELECT_SUBJECT)
      const objective = sql.literal(SELECT_OBJECTIVE)
      const question = sql.literal(SELECT_QUESTION)

      const subjects: LearningRepoShape["subjects"] = (of) =>
        subjectRows(
          "project" in of
            ? sql`${subject} WHERE s.project_id = ${of.project} ORDER BY s.created_at, s.rowid`
            : of.alone === true
              ? sql`${subject} WHERE s.profile_id = ${of.profile} AND s.project_id IS NULL ORDER BY s.created_at, s.rowid`
              : sql`${subject} WHERE s.profile_id = ${of.profile} ORDER BY s.created_at, s.rowid`,
        )

      const insertSubject: LearningRepoShape["insertSubject"] = (row, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({ ...row, created_at: now, updated_at: now })
          yield* sql`INSERT INTO learning_subjects ${sql.insert(values)}`
        }).pipe(Effect.orDie)

      const updateSubject: LearningRepoShape["updateSubject"] = (id, columns, now) =>
        Effect.gen(function* () {
          const { commit, ...rest } = columns
          const values = yield* encodeColumns({ ...rest, commit_sha: commit, updated_at: now })
          yield* sql`UPDATE learning_subjects SET ${sql.update(values)} WHERE id = ${id}`
        }).pipe(Effect.orDie)

      const deleteSubject: LearningRepoShape["deleteSubject"] = (id) =>
        Effect.gen(function* () {
          yield* sql`UPDATE tasks SET learning_subject_id = NULL WHERE learning_subject_id = ${id}`
          yield* sql`DELETE FROM learning_subjects WHERE id = ${id}`
        }).pipe(Effect.orDie)

      const objectives: LearningRepoShape["objectives"] = (ids) =>
        ids.length === 0 ? Effect.succeed([]) : objectiveRows(sql`${objective} WHERE ${sql.in("subject_id", ids)} ORDER BY subject_id, number`)

      const questions: LearningRepoShape["questions"] = (ids) =>
        ids.length === 0 ? Effect.succeed([]) : questionRows(sql`${question} WHERE ${sql.in("subject_id", ids)} ORDER BY subject_id, number`)

      const insertObjective: LearningRepoShape["insertObjective"] = (row, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({
            id: row.id,
            subject_id: row.subject_id,
            text: row.text,
            core: row.core,
            refs: row.refs,
            kinds: row.kinds,
            check_command: row.check,
            retired: row.retired,
            created_at: now,
            updated_at: now,
          })
          const next = yield* sql<{
            readonly n: number
          }>`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM learning_objectives WHERE subject_id = ${row.subject_id}`
          yield* sql`INSERT INTO learning_objectives ${sql.insert({ ...values, number: row.number ?? next[0]?.n ?? 1 })}`
          const made = yield* first(objectiveRows(sql`${objective} WHERE id = ${row.id}`))
          if (made === null) return yield* Effect.die(new Error("the objective's row is gone"))
          return made
        }).pipe(Effect.orDie)

      const updateObjective: LearningRepoShape["updateObjective"] = (id, columns, now) =>
        Effect.gen(function* () {
          const { check, ...rest } = columns
          const values = yield* encodeColumns({ ...rest, check_command: check, updated_at: now })
          yield* sql`UPDATE learning_objectives SET ${sql.update(values)} WHERE id = ${id}`
        }).pipe(Effect.orDie)

      const insertQuestion: LearningRepoShape["insertQuestion"] = (row, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({
            id: row.id,
            subject_id: row.subject_id,
            objectives: row.objectives,
            kind: row.kind,
            final: row.final,
            prompt: row.prompt,
            options: row.options,
            starter: row.starter,
            language: row.language,
            expected: row.expected,
            check_command: row.check,
            commit_sha: row.commit,
            request_id: row.request_id,
            asked_at: now,
          })
          const next = yield* sql<{ readonly n: number }>`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM learning_questions WHERE subject_id = ${row.subject_id}`
          yield* sql`INSERT INTO learning_questions ${sql.insert({ ...values, number: next[0]?.n ?? 1 })}`
          const made = yield* first(questionRows(sql`${question} WHERE id = ${row.id}`))
          if (made === null) return yield* Effect.die(new Error("the question's row is gone"))
          return made
        }).pipe(Effect.orDie)

      const updateQuestion: LearningRepoShape["updateQuestion"] = (id, columns) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns(columns)
          if (Object.keys(values).length === 0) return
          yield* sql`UPDATE learning_questions SET ${sql.update(values)} WHERE id = ${id}`
        }).pipe(Effect.orDie)

      const preparedSelect = sql.literal(SELECT_PREPARED)
      const insertPrepared: LearningRepoShape["insertPrepared"] = (row, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({
            id: row.id,
            subject_id: row.subject_id,
            objectives: row.objectives,
            kind: row.kind,
            final: row.final,
            prompt: row.prompt,
            options: row.options,
            starter: row.starter,
            language: row.language,
            expected: row.expected,
            check_command: row.check,
            commit_sha: row.commit,
            created_at: now,
          })
          const next = yield* sql<{ readonly n: number }>`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM learning_prepared WHERE subject_id = ${row.subject_id}`
          yield* sql`INSERT INTO learning_prepared ${sql.insert({ ...values, number: next[0]?.n ?? 1 })}`
          const made = yield* first(preparedRows(sql`${preparedSelect} WHERE id = ${row.id}`))
          if (made === null) return yield* Effect.die(new Error("the prepared question's row is gone"))
          return made
        }).pipe(Effect.orDie)

      return LearningRepo.of({
        subjects,
        subject: (id) => first(subjectRows(sql`${subject} WHERE s.id = ${id}`)),
        byName: (profile, project, name) =>
          first(subjectRows(sql`${subject} WHERE s.profile_id = ${profile} AND s.project_id IS ${project} AND s.name = ${name.trim()} COLLATE NOCASE`)),
        ofThread: (task) => first(subjectRows(sql`${subject} WHERE s.task_id = ${task}`)),
        insertSubject,
        updateSubject,
        deleteSubject,
        objectives,
        questions,
        insertObjective,
        updateObjective,
        question: (id) => first(questionRows(sql`${question} WHERE id = ${id}`)),
        insertQuestion,
        updateQuestion,
        prepared: (id) => preparedRows(sql`${preparedSelect} WHERE subject_id = ${id} ORDER BY number`),
        insertPrepared,
        askedPrepared: (id, asked) => sql`UPDATE learning_prepared SET question_id = ${asked} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      })
    }),
  )
}
