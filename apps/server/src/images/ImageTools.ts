import { Effect, FileSystem, Layer, Option } from "effect"
import { Base64 } from "effect/encoding"
import type { AttachmentId, ProjectImage, RunId, Task } from "@huntaway/contracts"
import { IMAGES_SERVER } from "@huntaway/shared"
import { text } from "../desktop/cua.ts"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import { ToolError } from "../mcp/tool.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Attachments, mime } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { ImageModel } from "./ImageModel.ts"
import { Images } from "./Images.ts"
import type { ImageSource, StoredImage } from "./Images.ts"
import { AttachImage, EditImage, GenerateImage, GetImage, imagesInstructions, ListImages } from "./tools.ts"

// HE-148: the `images` server, defined as a plugin's is (`McpServers.define`), so every agent's launch (Claude Code,
// Codex, an ACP agent) gives it to its runs without knowing of it, and a project turns it off by its name. Offered to the
// threads that are in a project, but reviews, when there's an Antigravity account to use.

/** The most images `list_images` lists. */
const LISTED = 50
/** The largest image an answer shows its agent, in base64: models refuse a larger one, and its whole thread with it. */
const MAX_SHOWN = 5 * 1024 * 1024

const refuse = (message: string) => Effect.fail(ToolError.other(message))

/** An image as `list_images` says it. */
const line = (image: ProjectImage, key: string | null, own: boolean) => {
  const by = image.task_id === null ? "a deleted task" : own ? `your task${image.attached ? ", attached" : ", not attached"}` : (key ?? "another task")
  const prompt = image.prompt.replace(/\s+/g, " ")
  return `${image.id}  ${image.title} (${image.name}, by ${by}, ${image.created_at.slice(0, 10)})\n  ${prompt.length > 200 ? `${prompt.slice(0, 199)}…` : prompt}`
}

/** The caller's project: a run can call a tool it wasn't offered by its name. */
const projectOf = (task: Task) =>
  task.project_id === null || task.kind === "review"
    ? refuse("The images tools are for a project's tasks, not a review or a thread in no project.")
    : Effect.succeed(task.project_id)

/** An image as a tool's answer: the agent sees it (unless it's too large to), with what's said of it. */
const shown = (image: ProjectImage, data: string, said: ReadonlyArray<string | null>) => ({
  content: [
    ...(data.length > MAX_SHOWN ? [] : [{ type: "image", data, mimeType: mime(image.name) }]),
    { type: "text", text: said.filter((s) => s !== null).join("\n") },
  ],
})
const copyAt = (path: string | null) => (path === null ? null : `A copy you can use: ${path}`)

export const ImageTools = Layer.effectDiscard(
  Effect.gen(function* () {
    const servers = yield* McpServers
    const model = yield* ImageModel
    const images = yield* Images
    const attachments = yield* Attachments
    const tasks = yield* TaskRepo
    const runs = yield* RunRepo
    const tmp = yield* TaskTmp
    const fs = yield* FileSystem.FileSystem

    const generatorsForRun = Effect.fnUntraced(function* (id: RunId) {
      const run = Option.getOrNull(yield* runs.get(id))
      const task = run === null ? null : yield* tasks.get(run.task_id)
      if (task === null || task.project_id === null || task.kind === "review") return []
      return yield* model.generators(task)
    })
    const offeredRun = (id: RunId) => Effect.map(generatorsForRun(id), (gens) => gens.length > 0)

    /** The image, if it's in the caller's project. */
    const own = Effect.fnUntraced(function* (task: Task, id: AttachmentId) {
      const project = yield* projectOf(task)
      const image = yield* images.get(id).pipe(Effect.catchTag("ImageNotFound", () => Effect.succeed(null)))
      if (image === null || image.project_id !== project) return yield* refuse(`There's no image ${id} in your project's gallery (list_images lists them).`)
      return image
    })

    /** A copy of the file in the task's temp folder, which its agent reads and copies from without asking. Its path, or null. */
    const copied = Effect.fnUntraced(function* (task: Task, image: ProjectImage, bytes: Uint8Array) {
      const dir = yield* tmp.ensure(task)
      if (dir === null) return null
      const path = `${dir}/images/${image.id.slice(0, 8)}-${image.name}`
      return yield* fs.makeDirectory(`${dir}/images`, { recursive: true }).pipe(
        Effect.andThen(fs.writeFile(path, bytes)),
        Effect.as(path),
        Effect.catch((e) => Effect.as(Effect.logWarning(`image ${image.id}: copying it for task ${task.id}: ${e.message}`), null)),
      )
    })

    const present = Effect.fnUntraced(function* (task: Task, made: StoredImage, attached: boolean) {
      return shown(made.image, Base64.encode(made.bytes), [
        `Image ${made.image.id} is in the project's gallery${attached ? " and attached to your task" : ""}. The user sees it in your thread, in place of this call.`,
        copyAt(yield* copied(task, made.image, made.bytes)),
        // How the thread finds the image (`generatedImage`), and what keeps its file for the thread.
        `(Kept as ${made.path}.)`,
      ])
    })

    yield* servers.serveWhen(IMAGES_SERVER, model.installed)
    yield* servers.define(IMAGES_SERVER, {
      title: "huntaway-images",
      instructions: (run) => Effect.map(generatorsForRun(run), (gens) => (gens.length > 0 ? imagesInstructions(gens) : null)),
      offers: (run) => offeredRun(run),
      // Its tools write only the gallery and the task's temp folder.
      preApproved: true,
      maxRequestBytes: 1024 * 1024,
    })
    yield* servers.add(IMAGES_SERVER, [
      localToolHandler(GenerateImage, (a, caller) =>
        Effect.gen(function* () {
          yield* projectOf(caller.task)
          const attached = a.attach !== false
          const made = yield* images
            .generate(caller.task, {
              title: a.title,
              prompt: a.prompt,
              aspect_ratio: a.aspect_ratio ?? null,
              attached,
              generator: a.generator ?? null,
            })
            .pipe(Effect.mapError((e) => ToolError.other(e.reason)))
          return yield* present(caller.task, made, attached)
        }),
      ),
      localToolHandler(EditImage, (a, caller) =>
        Effect.gen(function* () {
          yield* projectOf(caller.task)
          let source: ImageSource
          if (a.id !== undefined && a.path !== undefined)
            return yield* refuse("Give either id (an image in the project's gallery) or path (a local image file), not both.")
          if (a.id !== undefined) source = { _tag: "Gallery", id: a.id }
          else if (a.path !== undefined) source = { _tag: "File", path: a.path }
          else return yield* refuse("Give either id (an image in the project's gallery) or path (a local image file).")
          const attached = a.attach !== false
          const made = yield* images
            .edit(caller.task, {
              source,
              title: a.title,
              prompt: a.prompt,
              aspect_ratio: a.aspect_ratio ?? null,
              attached,
              generator: a.generator ?? null,
            })
            .pipe(Effect.mapError((e) => ToolError.other(e.reason)))
          return yield* present(caller.task, made, attached)
        }),
      ),
      localToolHandler(ListImages, (_a, caller) =>
        Effect.gen(function* () {
          const all = yield* images.list(yield* projectOf(caller.task))
          if (all.length === 0) return text("The project's gallery has no images yet.")
          const listed = all.slice(0, LISTED)
          const keys = new Map((yield* tasks.getMany(listed.flatMap((i) => (i.task_id === null ? [] : [i.task_id])))).map((t) => [t.id, t.key]))
          const lines = listed.map((i) => line(i, i.task_id === null ? null : (keys.get(i.task_id) ?? null), i.task_id === caller.task.id))
          return text([...lines, ...(all.length > LISTED ? [`(The newest ${LISTED} of ${all.length}.)`] : [])].join("\n"))
        }),
      ),
      localToolHandler(GetImage, (a, caller) =>
        Effect.gen(function* () {
          const image = yield* own(caller.task, a.id)
          const file = yield* attachments.get(image.id, image.name).pipe(Effect.mapError(() => ToolError.other(`The file of image ${a.id} is gone.`)))
          const bytes = yield* Effect.orDie(Effect.fromResult(Base64.decode(file.data)))
          return shown(image, file.data, [`${image.title}: ${image.prompt}`, copyAt(yield* copied(caller.task, image, bytes))])
        }),
      ),
      localToolHandler(AttachImage, (a, caller) =>
        Effect.gen(function* () {
          const image = yield* own(caller.task, a.id)
          if (image.task_id !== caller.task.id) return yield* refuse("An image is attached only to the task that generated it, and that isn't yours.")
          const attached = a.attached !== false
          yield* images.attach(a.id, attached).pipe(Effect.mapError(() => ToolError.other(`Image ${a.id} is gone.`)))
          return text(attached ? "It's attached to your task." : "It's off your task, and still in the gallery.")
        }),
      ),
    ])
  }),
)
