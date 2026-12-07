import { Context, Effect, Layer, Schema } from "effect"
import type { AspectRatio, AttachmentId, ProjectId, ProjectImage, Task, TaskId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { ImageFailed, ImageModel } from "./ImageModel.ts"
import { ImageRepo } from "./ImageRepo.ts"

// HE-148: the images agents generate (docs/plan/07-agents.md, Generated images): each kept as an attachment, in its
// project's gallery (`project_images`), and attached to the task that generated it unless the agent says not to.

export class ImageNotFound extends Schema.TaggedError<ImageNotFound, { readonly brand: unique symbol }>()("ImageNotFound", { id: Schema.String }) {}

export interface ImageRequest {
  readonly title: string
  readonly prompt: string
  readonly aspect_ratio: AspectRatio | null
  readonly attached: boolean
}

export interface ImagesShape {
  /** A project's gallery, the newest first. */
  readonly list: (project: ProjectId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  /** The images attached to a task, the newest first. */
  readonly ofTask: (task: TaskId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  readonly get: (id: AttachmentId) => Effect.Effect<ProjectImage, ImageNotFound>
  /** Generates an image for `task`, in its project's gallery: refused for a task in no project. */
  readonly generate: (
    task: Task,
    request: ImageRequest,
  ) => Effect.Effect<{ readonly image: ProjectImage; readonly path: string; readonly bytes: Uint8Array }, ImageFailed>
  /** Attaches an image to the task that generated it, or takes it off. */
  readonly attach: (id: AttachmentId, attached: boolean) => Effect.Effect<ProjectImage, ImageNotFound>
  /** Takes an image out of its gallery. Its file goes once no thread refers to it either (`Attachments.prune`). */
  readonly remove: (id: AttachmentId) => Effect.Effect<void, ImageNotFound>
}

export class Images extends Context.Service<Images, ImagesShape>()("huntaway-server/images/Images") {
  static readonly layer = Layer.effect(
    Images,
    Effect.gen(function* () {
      const db = yield* Db
      const repo = yield* ImageRepo
      const model = yield* ImageModel
      const attachments = yield* Attachments
      const events = yield* Events

      const get = Effect.fnUntraced(function* (id: AttachmentId) {
        const image = yield* repo.get(id)
        if (image === null) return yield* new ImageNotFound({ id })
        return image
      })

      const generate = Effect.fn("Images.generate")(function* (task: Task, request: ImageRequest) {
        const project = task.project_id
        if (project === null) return yield* new ImageFailed({ reason: "Images are kept in a project's gallery, and this thread is in no project." })
        const made = yield* model.generate(task, request.prompt, request.aspect_ratio)
        const name = `${
          request.title
            .trim()
            .replace(/[^A-Za-z0-9]+/g, "-")
            .replace(/^-|-$/g, "")
            .toLowerCase()
            .slice(0, 60) || "image"
        }.${made.extension}`
        const kept = yield* attachments.save(name, made.bytes).pipe(Effect.mapError((e) => new ImageFailed({ reason: e.reason })))
        const image: ProjectImage = {
          id: kept.id,
          project_id: project,
          task_id: task.id,
          attached: request.attached,
          title: request.title.trim(),
          prompt: request.prompt,
          aspect_ratio: request.aspect_ratio,
          name: kept.name,
          size: kept.size,
          created_at: yield* nowTimestamp,
        }
        yield* db.tx(Effect.andThen(repo.insert(image), events.emit({ type: "images", project_id: project })))
        return { image, path: kept.path, bytes: made.bytes }
      })

      const attach = Effect.fn("Images.attach")(function* (id: AttachmentId, attached: boolean) {
        return yield* db.tx(
          Effect.gen(function* () {
            const image = yield* get(id)
            if (image.attached === attached) return image
            yield* repo.attach(id, attached)
            yield* events.emit({ type: "images", project_id: image.project_id })
            return { ...image, attached }
          }),
        )
      })

      const remove = Effect.fn("Images.remove")(function* (id: AttachmentId) {
        yield* db.tx(
          Effect.gen(function* () {
            const image = yield* get(id)
            yield* repo.delete(id)
            yield* events.emit({ type: "images", project_id: image.project_id })
          }),
        )
      })

      return Images.of({ list: repo.list, ofTask: repo.ofTask, get, generate, attach, remove })
    }),
  )
}
