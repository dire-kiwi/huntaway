import { Context, Effect, Layer, Schema } from "effect"
import { GuideAnchor, GuideCommentId, GuideMessage, SubjectId, Timestamp } from "@huntaway/contracts"
import type { GuideComment, GuidePage } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, JsonColumn, rowsOf } from "../platform/columns.ts"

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

export type NewPage = Omit<GuidePage, "updated_at">
export type NewComment = Pick<GuideComment, "id" | "subject_id" | "page" | "quote" | "anchor" | "messages">

export class GuideRepo extends Context.Service<GuideRepo>()("huntaway-server/learning/GuideRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const comment = sql.literal("SELECT id, subject_id, number, page, quote, anchor, messages, resolved, created_at, updated_at FROM learning_guide_comments")

    const pages = (subject: SubjectId) =>
      pageRows(sql`SELECT path, title, content, updated_at FROM learning_guide_pages WHERE subject_id = ${subject} ORDER BY position, path`)

    const replacePages = (subject: SubjectId, given: ReadonlyArray<NewPage>, now: Timestamp) =>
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

    const insertComment = (row: NewComment, now: Timestamp) =>
      Effect.gen(function* () {
        const values = yield* encodeColumns({ ...row, created_at: now, updated_at: now })
        const next = yield* sql<{ readonly n: number }>`UPDATE learning_subjects SET guide_comment_seq = guide_comment_seq + 1
          WHERE id = ${row.subject_id} RETURNING guide_comment_seq AS n`
        const number = next[0]?.n
        if (number === undefined) return yield* Effect.die(new Error("the question's subject is gone"))
        yield* sql`INSERT INTO learning_guide_comments ${sql.insert({ ...values, number })}`
        const made = yield* first(commentRows(sql`${comment} WHERE id = ${row.id}`))
        return made === null ? yield* Effect.die(new Error("the question's row is gone")) : made
      }).pipe(Effect.orDie)

    const updateComment = (id: GuideCommentId, columns: Partial<Pick<GuideComment, "messages" | "resolved">>, now: Timestamp) =>
      encodeColumns({ ...columns, updated_at: now }).pipe(
        Effect.flatMap((v) => sql`UPDATE learning_guide_comments SET ${sql.update(v)} WHERE id = ${id}`),
        Effect.asVoid,
        Effect.orDie,
      )

    return {
      pages,
      replacePages,
      comments: (subject: SubjectId) => commentRows(sql`${comment} WHERE subject_id = ${subject} ORDER BY number`),
      comment: (id: GuideCommentId) => first(commentRows(sql`${comment} WHERE id = ${id}`)),
      commentNumbered: (subject: SubjectId, number: number) => first(commentRows(sql`${comment} WHERE subject_id = ${subject} AND number = ${number}`)),
      insertComment,
      updateComment,
      deleteComment: (id: GuideCommentId) => sql`DELETE FROM learning_guide_comments WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      moveComment: (id: GuideCommentId, page: string) =>
        sql`UPDATE learning_guide_comments SET page = ${page} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
    }
  }),
}) {
  static readonly layer = Layer.effect(GuideRepo, GuideRepo.make)
}
