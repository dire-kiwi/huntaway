import { Context, Effect, FileSystem, Layer, Option, Path, Schema } from "effect"
import { Base64 } from "effect/encoding"
import type { AspectRatio, AttachmentId, ImageGenerator, ProjectId, ProjectImage, Task, TaskId } from "@huntaway/contracts"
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

// HE-148 / HE-153: the images agents generate or edit (docs/plan/07-agents.md, Generated images): each kept as an
// attachment, in its project's gallery (`project_images`), and attached to the task that made it unless the agent says
// not to.

export class ImageNotFound extends Schema.TaggedError<ImageNotFound, { readonly brand: unique symbol }>()("ImageNotFound", { id: Schema.String }) {}

export interface ImageRequest {
  readonly title: string
  readonly prompt: string
  readonly aspect_ratio: AspectRatio | null
  readonly attached: boolean
  readonly generator?: ImageGenerator | null
}

/** What `Images.edit` starts from: an image in the project's gallery, or a local file the task may read. */
export type ImageSource = { readonly _tag: "Gallery"; readonly id: AttachmentId } | { readonly _tag: "File"; readonly path: string }

export interface EditImageRequest extends ImageRequest {
  readonly source: ImageSource
}

export interface StoredImage {
  readonly image: ProjectImage
  readonly path: string
  readonly bytes: Uint8Array
}

export interface ImagesShape {
  /** A project's gallery, the newest first. */
  readonly list: (project: ProjectId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  /** The images attached to a task, the newest first. */
  readonly ofTask: (task: TaskId) => Effect.Effect<ReadonlyArray<ProjectImage>>
  readonly get: (id: AttachmentId) => Effect.Effect<ProjectImage, ImageNotFound>
  /** Generates an image for `task`, in its project's gallery: refused for a task in no project. */
  readonly generate: (task: Task, request: ImageRequest) => Effect.Effect<StoredImage, ImageFailed>
  /** Edits an existing image for `task`, saving the edited image as a new entry in its project's gallery. */
  readonly edit: (task: Task, request: EditImageRequest) => Effect.Effect<StoredImage, ImageFailed>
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
        if (image === null) return yield* new ImageNotFound({ id })
        return image
      })

      const keep = Effect.fnUntraced(function* (task: Task, project: ProjectId, request: ImageRequest, made: GeneratedFile) {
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

      /** Reads and validates the source image for `edit`, keeping `File` paths within the task's own folders. */
      const readSource = Effect.fnUntraced(function* (task: Task, project: ProjectId, source: ImageSource) {
        if (source._tag === "Gallery") {
          const existing = yield* repo.get(source.id)
          if (existing === null || existing.project_id !== project)
            return yield* new ImageFailed({ reason: `There's no image ${source.id} in your project's gallery (list_images lists them).` })
          const file = yield* attachments
            .get(existing.id, existing.name)
            .pipe(Effect.mapError(() => new ImageFailed({ reason: `The file of image ${source.id} is gone.` })))
          const bytes = yield* Effect.orDie(Effect.fromResult(Base64.decode(file.data)))
          const extension = imageExtension(bytes)
          if (extension === null) return yield* new ImageFailed({ reason: `Image ${source.id} isn't a supported image (PNG, JPEG, WebP or GIF).` })
          return { bytes, extension }
        }
        const projectRow = Option.getOrNull(yield* projects.get(project))
        const workspace = task.worktree_path ?? projectRow?.repo_path ?? null
        let candidate: string
        if (path.isAbsolute(source.path)) {
          candidate = source.path
        } else {
          if (workspace === null) return yield* new ImageFailed({ reason: "Relative image paths need a task workspace." })
          candidate = path.resolve(workspace, source.path)
        }
        const realTarget = yield* fs
          .realPath(candidate)
          .pipe(Effect.mapError((e) => new ImageFailed({ reason: `Can't read image at ${source.path}: ${e.message}` })))
        const allowed = [...(workspace === null ? [] : [workspace]), tmp.dir(task), dataDir.documents(task.id), ...(yield* attachments.dirsFor(task.id, ""))]
        const realRoots = (yield* Effect.forEach(
          allowed,
          (dir) =>
            fs.realPath(dir).pipe(
              Effect.map((r) => [r]),
              Effect.orElseSucceed((): ReadonlyArray<string> => []),
            ),
          { concurrency: 4 },
        )).flat()
        const inside = realRoots.some((root) => {
          const rel = path.relative(root, realTarget)
          return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))
        })
        if (!inside)
          return yield* new ImageFailed({
            reason: "Image path must be inside your workspace, temp folder, or task attachments (or pass a gallery image id).",
          })
        const info = yield* fs.stat(realTarget).pipe(Effect.mapError((e) => new ImageFailed({ reason: `Can't read image at ${source.path}: ${e.message}` })))
        if (info.type !== "File") return yield* new ImageFailed({ reason: `${source.path} isn't a file.` })
        if (Number(info.size) > MAX_BYTES) return yield* new ImageFailed({ reason: `The source image is larger than ${MAX_BYTES / 1024 / 1024} MB.` })
        const bytes = yield* fs
          .readFile(realTarget)
          .pipe(Effect.mapError((e) => new ImageFailed({ reason: `Can't read image at ${source.path}: ${e.message}` })))
        const extension = imageExtension(bytes)
        if (extension === null) return yield* new ImageFailed({ reason: `${source.path} isn't a supported image (PNG, JPEG, WebP or GIF).` })
        return { bytes, extension }
      })

      const generate = Effect.fn("Images.generate")(function* (task: Task, request: ImageRequest) {
        const project = task.project_id
        if (project === null) return yield* new ImageFailed({ reason: "Images are kept in a project's gallery, and this thread is in no project." })
        const made = yield* model.generate(task, request.prompt, request.aspect_ratio, request.generator ?? null)
        return yield* keep(task, project, request, made)
      })

      const edit = Effect.fn("Images.edit")(function* (task: Task, request: EditImageRequest) {
        const project = task.project_id
        if (project === null) return yield* new ImageFailed({ reason: "Images are kept in a project's gallery, and this thread is in no project." })
        const source = yield* readSource(task, project, request.source)
        const made = yield* model.edit(task, source, request.prompt, request.aspect_ratio, request.generator ?? null)
        return yield* keep(task, project, request, made)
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

      return Images.of({ list: repo.list, ofTask: repo.ofTask, get, generate, edit, attach, remove })
    }),
  )
}
