import { Context, Effect, Layer, Schema, SchemaTransformation } from "effect"
import { PenColor, PenId, ProfileId, TaskId, Timestamp } from "@huntaway/contracts"
import { Bit, encodeColumns, exec, firstOrNull, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { penColorOf } from "./penChecks.ts"

const ColorColumn = Schema.String.pipe(Schema.decodeTo(PenColor, SchemaTransformation.transform<PenColor, string>({ decode: penColorOf, encode: (c) => c })))

export const PenRow = Schema.Struct({
  id: PenId,
  profile_id: ProfileId,
  name: Schema.String,
  position: Schema.Finite,
  active: Bit,
  thread_id: Schema.NullOr(TaskId),
  color: ColorColumn,
  created_at: Timestamp,
  updated_at: Timestamp,
  task_count: Schema.Int,
})

const SELECT = `SELECT p.id, p.profile_id, p.name, p.position, p.active, p.thread_id, p.color, p.created_at, p.updated_at,
  (SELECT COUNT(*) FROM tasks t WHERE t.pen_id = p.id AND t.kind = 'task') AS task_count FROM pens p`
const readPens = rowsOf(PenRow)
const firstPen = firstOrNull(PenRow)

export interface PenColumns {
  readonly name?: string | undefined
  readonly active?: boolean | undefined
  readonly color?: PenColor | undefined
  readonly thread_id?: TaskId | null | undefined
}

export class PenRepo extends Context.Service<PenRepo>()("huntaway-server/tasks/PenRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const select = sql.literal(SELECT)
    return {
      all: readPens(sql`${select} ORDER BY p.profile_id, p.position, p.created_at`),
      list: (profile: ProfileId) => readPens(sql`${select} WHERE p.profile_id = ${profile} ORDER BY p.position, p.created_at`),
      get: (id: string) => firstPen(sql`${select} WHERE p.id = ${id}`),
      byName: (profile: ProfileId, name: string) => firstPen(sql`${select} WHERE p.profile_id = ${profile} AND p.name = ${name.trim()} COLLATE NOCASE`),
      insert: (pen: {
        readonly id: PenId
        readonly profile_id: ProfileId
        readonly name: string
        readonly active: boolean
        readonly color: PenColor
        readonly now: Timestamp
      }) =>
        exec(sql`INSERT INTO pens (id, profile_id, name, position, active, color, created_at, updated_at)
          VALUES (${pen.id}, ${pen.profile_id}, ${pen.name}, (SELECT COALESCE(MAX(position), 0) + 1 FROM pens WHERE profile_id = ${pen.profile_id}),
                  ${pen.active ? 1 : 0}, ${pen.color}, ${pen.now}, ${pen.now})`),
      update: (id: PenId, columns: PenColumns, now: Timestamp) =>
        Effect.flatMap(encodeColumns({ ...columns, updated_at: now }), (values) => exec(sql`UPDATE pens SET ${sql.update(values)} WHERE id = ${id}`)),
      order: (ids: ReadonlyArray<PenId>) =>
        Effect.forEach(ids, (id, i) => sql`UPDATE pens SET position = ${i + 1} WHERE id = ${id}`, { concurrency: 1, discard: true }).pipe(Effect.orDie),
      delete: (id: PenId) =>
        Effect.gen(function* () {
          const left = yield* sql<{ readonly id: TaskId }>`UPDATE tasks SET pen_id = NULL WHERE pen_id = ${id} RETURNING id`
          yield* sql`DELETE FROM pens WHERE id = ${id}`
          return left.map((r) => r.id)
        }).pipe(Effect.orDie),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
