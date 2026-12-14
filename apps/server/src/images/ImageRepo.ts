import { Context, Effect, Layer, Schema } from "effect"
import { ProjectImage } from "@huntaway/contracts"
import type { AttachmentId, ProjectId, TaskId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, exec, firstOrNull, rowsOf } from "../platform/columns.ts"

const ImageRow = Schema.Struct({ ...ProjectImage.fields, attached: Bit })
const readImages = rowsOf(ImageRow)
const readImage = firstOrNull(ImageRow)

export class ImageRepo extends Context.Service<ImageRepo>()("huntaway-server/images/ImageRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const image = sql.literal("SELECT id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at FROM project_images")
    return {
      list: (project: ProjectId) => readImages(sql`${image} WHERE project_id = ${project} ORDER BY created_at DESC, rowid DESC`),
      ofTask: (task: TaskId) => readImages(sql`${image} WHERE task_id = ${task} AND attached = 1 ORDER BY created_at DESC, rowid DESC`),
      get: (id: AttachmentId) => readImage(sql`${image} WHERE id = ${id}`),
      insert: (row: ProjectImage) => exec(Effect.flatMap(encodeColumns(row), (values) => sql`INSERT INTO project_images ${sql.insert(values)}`)),
      attach: (id: AttachmentId, attached: boolean) => exec(sql`UPDATE project_images SET attached = ${attached ? 1 : 0} WHERE id = ${id}`),
      delete: (id: AttachmentId) => exec(sql`DELETE FROM project_images WHERE id = ${id}`),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
