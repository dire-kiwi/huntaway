import { Context, Effect, Layer, Schema } from "effect"
import { ProjectImage } from "@huntaway/contracts"
import type { AttachmentId, ProjectId, TaskId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, rowsOf } from "../platform/columns.ts"

// The `project_images` rows (HE-148): single statements; `SqlError` and `SchemaError` are defects.

const readImages = rowsOf(Schema.Struct({ ...ProjectImage.fields, attached: Bit }))

export interface ImageRepoShape {
  /** A project's, the newest first. */
  readonly list: (project: ProjectId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  /** Those attached to a task, the newest first. */
  readonly ofTask: (task: TaskId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  readonly get: (id: AttachmentId) => Effect.Effect<ProjectImage | null>
  readonly insert: (image: ProjectImage) => Effect.Effect<void>
  readonly attach: (id: AttachmentId, attached: boolean) => Effect.Effect<void>
  readonly delete: (id: AttachmentId) => Effect.Effect<void>
}

export class ImageRepo extends Context.Service<ImageRepo, ImageRepoShape>()("huntaway-server/images/ImageRepo") {
  static readonly layer = Layer.effect(
    ImageRepo,
    Effect.gen(function* () {
      const { sql } = yield* Db
      const image = sql.literal("SELECT id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at FROM project_images")
      return ImageRepo.of({
        list: (project) => readImages(sql`${image} WHERE project_id = ${project} ORDER BY created_at DESC, rowid DESC`),
        ofTask: (task) => readImages(sql`${image} WHERE task_id = ${task} AND attached = 1 ORDER BY created_at DESC, rowid DESC`),
        get: (id) => Effect.map(readImages(sql`${image} WHERE id = ${id}`), (rows) => rows[0] ?? null),
        insert: (row) =>
          Effect.flatMap(encodeColumns(row), (values) => sql`INSERT INTO project_images ${sql.insert(values)}`).pipe(Effect.asVoid, Effect.orDie),
        attach: (id, attached) => sql`UPDATE project_images SET attached = ${attached ? 1 : 0} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
        delete: (id) => sql`DELETE FROM project_images WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      })
    }),
  )
}
