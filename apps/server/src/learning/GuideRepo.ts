import { Context, Effect, Layer, Schema } from "effect"
import { GuideAnchor, GuideCommentId, GuideMessage, SubjectId, Timestamp } from "@huntaway/contracts"
import type { GuideComment, GuidePage } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, JsonColumn, rowsOf } from "../platform/columns.ts"

// A guide's tables (HE-137, docs/plan/16-learning.md, "The guide"): `learning_guide_pages` (a subject's pages as last
// published, in reading order) and `learning_guide_comments` (the questions asked on them, with what was said under
// each). Single statements; `SqlError` and `SchemaError` are defects. Nothing here waits.

const PageRow = Schema.Struct({ path: Schema.String, title: Schema.String, content: Schema.String, updated_at: Timestamp })

const CommentRow = Schema.Struct({
  id: GuideCommentId,
  subject_id: SubjectId,
  number: Schema.Int,
  page: Schema.String,
  quote: Schema.String,
  anchor: JsonColumn(GuideAnchor, {}),
  messages: JsonColumn(Schema.Array(GuideMessage), []),
  resolved: Bit,
  created_at: Timestamp,
  updated_at: Timestamp,
})

const pageRows = rowsOf(PageRow)
const commentRows = rowsOf(CommentRow)
const first = <A>(found: Effect.Effect<ReadonlyArray<A>>) => Effect.map(found, (list) => list[0] ?? null)

/** A page as it's published: its place in the guide is its place in the list. */
export type NewPage = Omit<GuidePage, "updated_at">

/** A new question's row: numbered by its subject's count of them (`C<n>`, never reused). */
export type NewComment = Pick<GuideComment, "id" | "subject_id" | "page" | "quote" | "anchor" | "messages">

export interface GuideRepoShape {
  /** A subject's pages, in reading order. */
  readonly pages: (subject: SubjectId) => Effect.Effect<ReadonlyArray<GuidePage>>
  /**
   * Makes `pages` the subject's guide, in that order: one whose title or content differs from what was there is
   * written with `now`, one that's the same keeps its time, and the pages not among them go. In the caller's transaction.
   */
  readonly replacePages: (subject: SubjectId, pages: ReadonlyArray<NewPage>, now: Timestamp) => Effect.Effect<void>
  /** A subject's questions, in the order asked. */
  readonly comments: (subject: SubjectId) => Effect.Effect<ReadonlyArray<GuideComment>>
  readonly comment: (id: GuideCommentId) => Effect.Effect<GuideComment | null>
  /** A subject's question by its number (`C3`). */
  readonly commentNumbered: (subject: SubjectId, number: number) => Effect.Effect<GuideComment | null>
  /**
   * Adds a question, numbered from its subject's count of them (`learning_subjects.guide_comment_seq`, which only grows:
   * a deleted question's number isn't given again); in the caller's transaction, so two don't take one number.
   */
  readonly insertComment: (row: NewComment, now: Timestamp) => Effect.Effect<GuideComment>
  /** Writes what's given of a question, and `updated_at`. */
  readonly updateComment: (id: GuideCommentId, columns: Partial<Pick<GuideComment, "messages" | "resolved">>, now: Timestamp) => Effect.Effect<void>
  readonly deleteComment: (id: GuideCommentId) => Effect.Effect<void>
  /** Puts a question on another page (its own was taken out of the guide). What was said under it, and when, is as it was. */
  readonly moveComment: (id: GuideCommentId, page: string) => Effect.Effect<void>
}

/** The repository of guides' pages and the questions asked on them. */
export class GuideRepo extends Context.Service<GuideRepo, GuideRepoShape>()("huntaway-server/learning/GuideRepo") {
  static readonly layer = Layer.effect(
    GuideRepo,
    Effect.gen(function* () {
      const { sql } = yield* Db
      const comment = sql.literal("SELECT id, subject_id, number, page, quote, anchor, messages, resolved, created_at, updated_at FROM learning_guide_comments")

      const pages: GuideRepoShape["pages"] = (subject) =>
        pageRows(sql`SELECT path, title, content, updated_at FROM learning_guide_pages WHERE subject_id = ${subject} ORDER BY position, path`)

      const replacePages: GuideRepoShape["replacePages"] = (subject, given, now) =>
        Effect.gen(function* () {
          const before = new Map((yield* pages(subject)).map((p) => [p.path, p]))
          yield* sql`DELETE FROM learning_guide_pages WHERE subject_id = ${subject}`
          for (const [position, page] of given.entries()) {
            const was = before.get(page.path)
            const same = was !== undefined && was.title === page.title && was.content === page.content
            yield* sql`INSERT INTO learning_guide_pages (subject_id, path, title, position, content, updated_at)
              VALUES (${subject}, ${page.path}, ${page.title}, ${position}, ${page.content}, ${same ? was.updated_at : now})`
          }
        }).pipe(Effect.orDie)

      const insertComment: GuideRepoShape["insertComment"] = (row, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({ ...row, created_at: now, updated_at: now })
          // From the subject's own count, which only grows: the number of a question that was deleted isn't given again.
          const next = yield* sql<{ readonly n: number }>`UPDATE learning_subjects SET guide_comment_seq = guide_comment_seq + 1
            WHERE id = ${row.subject_id} RETURNING guide_comment_seq AS n`
          const number = next[0]?.n
          if (number === undefined) return yield* Effect.die(new Error("the question's subject is gone"))
          yield* sql`INSERT INTO learning_guide_comments ${sql.insert({ ...values, number })}`
          const made = yield* first(commentRows(sql`${comment} WHERE id = ${row.id}`))
          if (made === null) return yield* Effect.die(new Error("the question's row is gone"))
          return made
        }).pipe(Effect.orDie)

      const updateComment: GuideRepoShape["updateComment"] = (id, columns, now) =>
        Effect.gen(function* () {
          const values = yield* encodeColumns({ ...columns, updated_at: now })
          yield* sql`UPDATE learning_guide_comments SET ${sql.update(values)} WHERE id = ${id}`
        }).pipe(Effect.orDie)

      return GuideRepo.of({
        pages,
        replacePages,
        comments: (subject) => commentRows(sql`${comment} WHERE subject_id = ${subject} ORDER BY number`),
        comment: (id) => first(commentRows(sql`${comment} WHERE id = ${id}`)),
        commentNumbered: (subject, number) => first(commentRows(sql`${comment} WHERE subject_id = ${subject} AND number = ${number}`)),
        insertComment,
        updateComment,
        deleteComment: (id) => sql`DELETE FROM learning_guide_comments WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
        moveComment: (id, page) => sql`UPDATE learning_guide_comments SET page = ${page} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      })
    }),
  )
}
