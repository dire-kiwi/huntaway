import { Context, Effect, Layer, Schema } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { DocumentVersion, TaskId } from "@huntaway/contracts"
import { Bit, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"

const Latest = Schema.Struct({ version: Schema.Int, content: Schema.String, open: Bit, created_at: Timestamp })
export type LatestVersion = typeof Latest.Type

const readLatest = rowsOf(Latest)
const readVersions = rowsOf(Schema.Struct({ version: Schema.Int, open: Bit, created_at: Timestamp, updated_at: Timestamp, size: Schema.Int }))
const readContent = rowsOf(Schema.Struct({ content: Schema.String }))

export class TaskDocumentRepo extends Context.Service<TaskDocumentRepo>()("huntaway-server/docs/TaskDocumentRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      latest: (task: TaskId, label: string) =>
        Effect.map(
          readLatest(sql`SELECT version, content, open, created_at FROM documents WHERE task_id = ${task} AND label = ${label} ORDER BY version DESC LIMIT 1`),
          (rows) => rows[0] ?? null,
        ),
      insert: (task: TaskId, label: string, version: number, content: string, open: boolean, at: Timestamp) =>
        sql`INSERT INTO documents (task_id, label, version, content, open, created_at, updated_at)
          VALUES (${task}, ${label}, ${version}, ${content}, ${open ? 1 : 0}, ${at}, ${at})`.pipe(Effect.asVoid, Effect.orDie),
      update: (task: TaskId, label: string, version: number, content: string, open: boolean, at: Timestamp) =>
        sql`UPDATE documents SET content = ${content}, open = ${open ? 1 : 0}, updated_at = ${at}
          WHERE task_id = ${task} AND label = ${label} AND version = ${version}`.pipe(Effect.asVoid, Effect.orDie),
      close: (task: TaskId, label?: string) =>
        (label === undefined
          ? sql`UPDATE documents SET open = 0 WHERE task_id = ${task} AND open = 1`
          : sql`UPDATE documents SET open = 0 WHERE task_id = ${task} AND label = ${label} AND open = 1`
        ).pipe(Effect.asVoid, Effect.orDie),
      versions: (task: TaskId, label: string): Effect.Effect<ReadonlyArray<DocumentVersion>> =>
        readVersions(
          sql`SELECT version, open, created_at, updated_at, length(content) AS size FROM documents WHERE task_id = ${task} AND label = ${label} ORDER BY version`,
        ),
      content: (task: TaskId, label: string, version: number) =>
        Effect.map(
          readContent(sql`SELECT content FROM documents WHERE task_id = ${task} AND label = ${label} AND version = ${version}`),
          (rows) => rows[0]?.content ?? null,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(TaskDocumentRepo, TaskDocumentRepo.make)
}
