import { Context, Effect, FileSystem, Layer, Option, Path, Schema } from "effect"
import { Base64 } from "effect/encoding"
import type { AspectRatio, AttachmentId, ImageGenerator, ProjectId, ProjectImage, Task } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { Attachments, MAX_BYTES } from "../tasks/Attachments.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { imageExtension } from "./antigravity.ts"
import { ImageFailed, ImageModel } from "./ImageModel.ts"
import type { GeneratedFile } from "./ImageModel.ts"
import { ImageRepo } from "./ImageRepo.ts"

export class ImageNotFound extends Schema.TaggedError<ImageNotFound, { readonly brand: unique symbol }>()("ImageNotFound", { id: Schema.String }) {}

export interface ImageRequest {
  readonly title: string
  readonly prompt: string
  readonly aspect_ratio: AspectRatio | null
  readonly attached: boolean
  readonly generator?: ImageGenerator | null
}
export type ImageSource = { readonly _tag: "Gallery"; readonly id: AttachmentId } | { readonly _tag: "File"; readonly path: string }
export interface EditImageRequest extends ImageRequest {
  readonly source: ImageSource
}
export interface StoredImage {
  readonly image: ProjectImage
  readonly path: string
  readonly bytes: Uint8Array
}

const fail = (reason: string) => new ImageFailed({ reason })

export class Images extends Context.Service<Images>()("huntaway-server/images/Images", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const dataDir = yield* DataDir
    const repo = yield* ImageRepo
    const model = yield* ImageModel
    const attachments = yield* Attachments
    const events = yield* Events
    const projects = yield* ProjectRepo
    const tmp = yield* TaskTmp
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path

    const get = Effect.fnUntraced(function* (id: AttachmentId) {
      const image = yield* repo.get(id)
      return image === null ? yield* new ImageNotFound({ id }) : image
    })

    const keep = Effect.fnUntraced(function* (task: Task, project: ProjectId, request: ImageRequest, made: GeneratedFile) {
      const slug =
        request.title
          .trim()
          .replace(/[^A-Za-z0-9]+/g, "-")
          .replace(/^-|-$/g, "")
          .toLowerCase()
          .slice(0, 60) || "image"
      const kept = yield* attachments.save(`${slug}.${made.extension}`, made.bytes).pipe(Effect.mapError((e) => fail(e.reason)))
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

    const readSource = Effect.fnUntraced(function* (task: Task, project: ProjectId, source: ImageSource) {
      let bytes: Uint8Array
      let label: string
      if (source._tag === "Gallery") {
        const existing = yield* repo.get(source.id)
        if (existing === null || existing.project_id !== project)
          return yield* fail(`There's no image ${source.id} in your project's gallery (list_images lists them).`)
        const file = yield* attachments.get(existing.id, existing.name).pipe(Effect.mapError(() => fail(`The file of image ${source.id} is gone.`)))
        bytes = yield* Effect.orDie(Effect.fromResult(Base64.decode(file.data)))
        label = `Image ${source.id}`
      } else {
        const cantRead = (e: { readonly message: string }) => fail(`Can't read image at ${source.path}: ${e.message}`)
        const workspace = task.worktree_path ?? Option.getOrNull(yield* projects.get(project))?.repo_path ?? null
        if (!path.isAbsolute(source.path) && workspace === null) return yield* fail("Relative image paths need a task workspace.")
        const realTarget = yield* fs
          .realPath(path.isAbsolute(source.path) ? source.path : path.resolve(workspace ?? "", source.path))
          .pipe(Effect.mapError(cantRead))
        const allowed = [
          ...(workspace === null ? [] : [workspace]),
          ...tmp.dirs(task),
          dataDir.documents(task.id),
          ...(yield* attachments.dirsFor(task.id, "")),
        ]
        const realRoots = (yield* Effect.forEach(
          allowed,
          (dir) =>
            fs.realPath(dir).pipe(
              Effect.map((r) => [r]),
              Effect.orElseSucceed((): ReadonlyArray<string> => []),
            ),
          { concurrency: 4 },
        )).flat()
        if (
          !realRoots.some((root) => {
            const rel = path.relative(root, realTarget)
            return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))
          })
        )
          return yield* fail("Image path must be inside your workspace, temp folder, or task attachments (or pass a gallery image id).")
        const info = yield* fs.stat(realTarget).pipe(Effect.mapError(cantRead))
        if (info.type !== "File") return yield* fail(`${source.path} isn't a file.`)
        if (Number(info.size) > MAX_BYTES) return yield* fail(`The source image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
        bytes = yield* fs.readFile(realTarget).pipe(Effect.mapError(cantRead))
        label = source.path
      }
      const extension = imageExtension(bytes)
      return extension === null ? yield* fail(`${label} isn't a supported image (PNG, JPEG, WebP or GIF).`) : { bytes, extension }
    })

    const produce = Effect.fnUntraced(function* (task: Task, request: ImageRequest, source?: ImageSource) {
      const project = task.project_id
      if (project === null) return yield* fail("Images are kept in a project's gallery, and this thread is in no project.")
      const made = source
        ? yield* model.edit(task, yield* readSource(task, project, source), request.prompt, request.aspect_ratio, request.generator ?? null)
        : yield* model.generate(task, request.prompt, request.aspect_ratio, request.generator ?? null)
      return yield* keep(task, project, request, made)
    })

    const generate = Effect.fn("Images.generate")((task: Task, request: ImageRequest) => produce(task, request))
    const edit = Effect.fn("Images.edit")((task: Task, request: EditImageRequest) => produce(task, request, request.source))

    const attach = Effect.fn("Images.attach")((id: AttachmentId, attached: boolean) =>
      db.tx(
        Effect.gen(function* () {
          const image = yield* get(id)
          if (image.attached === attached) return image
          yield* repo.attach(id, attached)
          yield* events.emit({ type: "images", project_id: image.project_id })
          return Object.assign({}, image, { attached })
        }),
      ),
    )

    const remove = Effect.fn("Images.remove")((id: AttachmentId) =>
      db.tx(
        Effect.gen(function* () {
          const image = yield* get(id)
          yield* repo.delete(id)
          yield* events.emit({ type: "images", project_id: image.project_id })
        }),
      ),
    )

    return { list: repo.list, ofTask: repo.ofTask, get, generate, edit, attach, remove }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
