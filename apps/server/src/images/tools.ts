import { Schema } from "effect"
import { Tool } from "effect/ai"
import { AspectRatio, AttachmentId, ImageGenerator } from "@huntaway/contracts"
import { EDIT_IMAGE_TOOL, GENERATE_IMAGE_TOOL } from "@huntaway/shared"
import { DesktopContent } from "../desktop/cua.ts"
import { Rerunnable } from "../mcp/tool.ts"
import { generatorLabel } from "./codex.ts"

// HE-148 / HE-153 / HE-167: the `images` server's tools (docs/plan/07-agents.md, Generated images).

/** How the `images` server introduces itself for the generators available to a run (default first). */
export const imagesInstructions = (generators: ReadonlyArray<ImageGenerator>): string => {
  const first = generators[0]
  const second = generators[1]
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

const id = AttachmentId.annotate({ description: "The image's id, from generate_image, edit_image or list_images." })
const aspectRatio = Schema.optionalKey(AspectRatio.annotate({ description: "Width to height. Left out, the image model picks." }))
const generator = Schema.optionalKey(
  ImageGenerator.annotate({
    description: 'Which backend to use: "antigravity" (Antigravity) or "gpt_image" (GPT Image via Codex). Left out, uses the host\'s default.',
  }),
)
const attach = Schema.optionalKey(
  Schema.Boolean.annotate({
    description: "Whether it's attached to your task (default true). False keeps it in the gallery only: a draft, or one of several tries.",
  }),
)

export const GenerateImage = Tool.make(GENERATE_IMAGE_TOOL, {
  description:
    "Generate one image from a description. It takes about half a minute, up to a few minutes, and uses the user's image generator quota " +
    "(Antigravity or Codex GPT Image), so make what the task needs. The user sees the image in your thread in place of this call. To edit an " +
    "existing image, use edit_image.",
  parameters: Schema.Struct({
    prompt: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(8000)).annotate({
      description: "What the image shows: the subject, its setting, the style, colours, composition, and any text in it (in quotes).",
    }),
    title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(100)).annotate({
      description: "A short name for it in the gallery, which also names its file.",
    }),
    aspect_ratio: aspectRatio,
    generator,
    attach,
  }),
  success: DesktopContent,
})

export const EditImage = Tool.make(EDIT_IMAGE_TOOL, {
  description:
    "Edit an existing image according to a description, saving the result as a new image in the project's gallery (the original stays as " +
    "it was). Give either id (an image in the project's gallery, from generate_image, edit_image or list_images) or path (an image file " +
    "in your workspace, temp folder or task attachments). It takes about half a minute, up to a few minutes, and uses the user's image " +
    "generator quota (Antigravity or Codex GPT Image). The user sees the edited image in your thread in place of this call.",
  parameters: Schema.Struct({
    id: Schema.optionalKey(AttachmentId.annotate({ description: "The id of an image in the project's gallery to edit. Give either id or path." })),
    path: Schema.optionalKey(
      Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1000)).annotate({
        description: "Path to an image file to edit (absolute, or relative to your workspace). Give either id or path.",
      }),
    ),
    prompt: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(8000)).annotate({
      description: "What to change in the image: what to add, remove, restyle or adjust, and what to keep.",
    }),
    title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(100)).annotate({
      description: "A short name for the edited image in the gallery, which also names its file.",
    }),
    aspect_ratio: Schema.optionalKey(AspectRatio.annotate({ description: "Width to height. Left out, the image model keeps or picks one." })),
    generator,
    attach,
  }),
  success: DesktopContent,
})

export const ListImages = Tool.make("list_images", {
  description: "The images in your project's gallery, the newest first: each one's id, title, prompt, and the task that generated it.",
  parameters: Schema.Struct({}),
  success: DesktopContent,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)

export const GetImage = Tool.make("get_image", {
  description: "Look at an image in your project's gallery, and get a copy of its file in your temp folder.",
  parameters: Schema.Struct({ id }),
  success: DesktopContent,
})
  .annotate(Tool.Readonly, true)
  .annotate(Rerunnable, true)

export const AttachImage = Tool.make("attach_image", {
  description: "Attach an image your task generated to the task, or take it off the task (it stays in the gallery).",
  parameters: Schema.Struct({ id, attached: Schema.optionalKey(Schema.Boolean.annotate({ description: "False takes it off. Default true." })) }),
  success: DesktopContent,
}).annotate(Rerunnable, true)
