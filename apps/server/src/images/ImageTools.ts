import { Effect, FileSystem, Layer, Option, Schema } from "effect"
import { Base64 } from "effect/encoding"
import { AspectRatio, AttachmentId, ImageGenerator } from "@huntaway/contracts"
import type { ProjectImage, RunId, Task } from "@huntaway/contracts"
import { EDIT_IMAGE_TOOL, GENERATE_IMAGE_TOOL, IMAGES_SERVER } from "@huntaway/shared"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import { ToolError } from "../mcp/tool.ts"
import { contentTool, lookTool, opt, optBool, textContent as text } from "../mcp/toolHelpers.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Attachments, mime } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { generatorLabel } from "./codex.ts"
import { ImageModel } from "./ImageModel.ts"
import { Images } from "./Images.ts"
import type { ImageSource, StoredImage } from "./Images.ts"

export const imagesInstructions = (generators: ReadonlyArray<ImageGenerator>): string => {
  const [first, second] = generators
  const backend =
    first === undefined
      ? "with the user's configured image generator"
      : second === undefined
        ? `with ${generatorLabel(first)}`
        : `with ${generatorLabel(first)} by default, or ${generatorLabel(second)} (pass \`generator: "${second}"\`)`
  return (
    `\`images\` generates and edits images (illustrations, icons, textures, backgrounds, concept art) ${backend}, ` +
    "whatever agent you are. Each image goes in your project's gallery on the board, where the user sees every task's, and is attached to your " +
    "task. `generate_image` makes one from a description, `edit_image` edits an existing gallery image (by `id`) or a file in your workspace, " +
    "temp folder or task attachments (by `path`) into a new gallery image; both show you the result and put a copy in your temp folder, which " +
    "you can copy into the repository if the work needs it there. `list_images` and `get_image` find and fetch images the project already has. " +
    "Not for charts, diagrams or screenshots, which code draws exactly."
  )
}

const idArg = AttachmentId.annotate({ description: "The image's id, from generate_image, edit_image or list_images." })
const generatorArg = opt(
  ImageGenerator.annotate({
    description: 'Which backend to use: "antigravity" (Antigravity) or "gpt_image" (GPT Image via Codex). Left out, uses the host\'s default.',
  }),
)
const attachArg = optBool("Whether it's attached to your task (default true). False keeps it in the gallery only: a draft, or one of several tries.")
const titleArg = (d: string) => Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(100)).annotate({ description: d })
const promptArg = (d: string) => Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(8000)).annotate({ description: d })

export const GenerateImage = contentTool(
  GENERATE_IMAGE_TOOL,
  "Generate one image from a description. It takes about half a minute, up to a few minutes, and uses the user's image generator quota " +
    "(Antigravity or Codex GPT Image), so make what the task needs. The user sees the image in your thread in place of this call. To edit an " +
    "existing image, use edit_image.",
  {
    prompt: promptArg("What the image shows: the subject, its setting, the style, colours, composition, and any text in it (in quotes)."),
    title: titleArg("A short name for it in the gallery, which also names its file."),
    aspect_ratio: opt(AspectRatio.annotate({ description: "Width to height. Left out, the image model picks." })),
    generator: generatorArg,
    attach: attachArg,
  },
)

export const EditImage = contentTool(
  EDIT_IMAGE_TOOL,
  "Edit an existing image according to a description, saving the result as a new image in the project's gallery (the original stays as " +
    "it was). Give either id (an image in the project's gallery, from generate_image, edit_image or list_images) or path (an image file " +
    "in your workspace, temp folder or task attachments). It takes about half a minute, up to a few minutes, and uses the user's image " +
    "generator quota (Antigravity or Codex GPT Image). The user sees the edited image in your thread in place of this call.",
  {
    id: opt(AttachmentId.annotate({ description: "The id of an image in the project's gallery to edit. Give either id or path." })),
    path: opt(
      Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1000)).annotate({
        description: "Path to an image file to edit (absolute, or relative to your workspace). Give either id or path.",
      }),
    ),
    prompt: promptArg("What to change in the image: what to add, remove, restyle or adjust, and what to keep."),
    title: titleArg("A short name for the edited image in the gallery, which also names its file."),
    aspect_ratio: opt(AspectRatio.annotate({ description: "Width to height. Left out, the image model keeps or picks one." })),
    generator: generatorArg,
    attach: attachArg,
  },
)

export const ListImages = lookTool(
  "list_images",
  "The images in your project's gallery, the newest first: each one's id, title, prompt, and the task that generated it.",
  {},
)
export const GetImage = lookTool("get_image", "Look at an image in your project's gallery, and get a copy of its file in your temp folder.", { id: idArg })
export const AttachImage = contentTool(
  "attach_image",
  "Attach an image your task generated to the task, or take it off the task (it stays in the gallery).",
  { id: idArg, attached: optBool("False takes it off. Default true.") },
  { rerunnable: true },
)

const LISTED = 50
const MAX_SHOWN = 5 * 1024 * 1024
const refuse = (message: string) => Effect.fail(ToolError.other(message))

const line = (image: ProjectImage, key: string | null, own: boolean) => {
  const by = image.task_id === null ? "a deleted task" : own ? `your task${image.attached ? ", attached" : ", not attached"}` : (key ?? "another task")
  const prompt = image.prompt.replace(/\s+/g, " ")
  return `${image.id}  ${image.title} (${image.name}, by ${by}, ${image.created_at.slice(0, 10)})\n  ${prompt.length > 200 ? `${prompt.slice(0, 199)}…` : prompt}`
}

const projectOf = (task: Task) =>
  task.project_id === null || task.kind === "review"
    ? refuse("The images tools are for a project's tasks, not a review or a thread in no project.")
    : Effect.succeed(task.project_id)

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

    const own = Effect.fnUntraced(function* (task: Task, id: AttachmentId) {
      const project = yield* projectOf(task)
      const image = yield* images.get(id).pipe(Effect.catchTag("ImageNotFound", () => Effect.succeed(null)))
      return image === null || image.project_id !== project
        ? yield* refuse(`There's no image ${id} in your project's gallery (list_images lists them).`)
        : image
    })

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

    const runMake = Effect.fnUntraced(function* (task: Task, attached: boolean, make: Effect.Effect<StoredImage, { readonly reason: string }>) {
      yield* projectOf(task)
      const made = yield* make.pipe(Effect.mapError((e) => ToolError.other(e.reason)))
      return shown(made.image, Base64.encode(made.bytes), [
        `Image ${made.image.id} is in the project's gallery${attached ? " and attached to your task" : ""}. The user sees it in your thread, in place of this call.`,
        copyAt(yield* copied(task, made.image, made.bytes)),
        `(Kept as ${made.path}.)`,
      ])
    })

    yield* servers.serveWhen(IMAGES_SERVER, model.installed)
    yield* servers.define(IMAGES_SERVER, {
      title: "huntaway-images",
      instructions: (run) => Effect.map(generatorsForRun(run), (gens) => (gens.length > 0 ? imagesInstructions(gens) : null)),
      offers: offeredRun,
      preApproved: true,
      maxRequestBytes: 1024 * 1024,
    })
    yield* servers.add(IMAGES_SERVER, [
      localToolHandler(GenerateImage, (a, { task }) =>
        runMake(
          task,
          a.attach !== false,
          images.generate(task, {
            title: a.title,
            prompt: a.prompt,
            aspect_ratio: a.aspect_ratio ?? null,
            attached: a.attach !== false,
            generator: a.generator ?? null,
          }),
        ),
      ),
      localToolHandler(EditImage, (a, { task }) =>
        Effect.gen(function* () {
          yield* projectOf(task)
          if (a.id !== undefined && a.path !== undefined)
            return yield* refuse("Give either id (an image in the project's gallery) or path (a local image file), not both.")
          const source: ImageSource | null = a.id !== undefined ? { _tag: "Gallery", id: a.id } : a.path !== undefined ? { _tag: "File", path: a.path } : null
          if (source === null) return yield* refuse("Give either id (an image in the project's gallery) or path (a local image file).")
          const attached = a.attach !== false
          return yield* runMake(
            task,
            attached,
            images.edit(task, {
              source,
              title: a.title,
              prompt: a.prompt,
              aspect_ratio: a.aspect_ratio ?? null,
              attached,
              generator: a.generator ?? null,
            }),
          )
        }),
      ),
      localToolHandler(ListImages, (_a, { task }) =>
        Effect.gen(function* () {
          const all = yield* images.list(yield* projectOf(task))
          if (all.length === 0) return text("The project's gallery has no images yet.")
          const listed = all.slice(0, LISTED)
          const keys = new Map((yield* tasks.getMany(listed.flatMap((i) => (i.task_id === null ? [] : [i.task_id])))).map((t) => [t.id, t.key]))
          const lines = listed.map((i) => line(i, i.task_id === null ? null : (keys.get(i.task_id) ?? null), i.task_id === task.id))
          return text([...lines, ...(all.length > LISTED ? [`(The newest ${LISTED} of ${all.length}.)`] : [])].join("\n"))
        }),
      ),
      localToolHandler(GetImage, (a, { task }) =>
        Effect.gen(function* () {
          const image = yield* own(task, a.id)
          const file = yield* attachments.get(image.id, image.name).pipe(Effect.mapError(() => ToolError.other(`The file of image ${a.id} is gone.`)))
          const bytes = yield* Effect.orDie(Effect.fromResult(Base64.decode(file.data)))
          return shown(image, file.data, [`${image.title}: ${image.prompt}`, copyAt(yield* copied(task, image, bytes))])
        }),
      ),
      localToolHandler(AttachImage, (a, { task }) =>
        Effect.gen(function* () {
          const image = yield* own(task, a.id)
          if (image.task_id !== task.id) return yield* refuse("An image is attached only to the task that generated it, and that isn't yours.")
          const attached = a.attached !== false
          yield* images.attach(a.id, attached).pipe(Effect.mapError(() => ToolError.other(`Image ${a.id} is gone.`)))
          return text(attached ? "It's attached to your task." : "It's off your task, and still in the gallery.")
        }),
      ),
    ])
  }),
)
