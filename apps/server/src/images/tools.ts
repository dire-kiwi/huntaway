import { Schema } from "effect"
import { Tool } from "effect/ai"
import { AspectRatio, AttachmentId } from "@huntaway/contracts"
import { GENERATE_IMAGE_TOOL } from "@huntaway/shared"
import { DesktopContent } from "../desktop/cua.ts"
import { Rerunnable } from "../mcp/tool.ts"

// HE-148: the `images` server's tools (docs/plan/07-agents.md, Generated images).

export const IMAGES_INSTRUCTIONS =
  "`images` generates images (illustrations, icons, textures, backgrounds, concept art) with the user's Antigravity account, whatever " +
  "agent you are. Each image goes in your project's gallery on the board, where the user sees every task's, and is attached to your " +
  "task. `generate_image` makes one from a description, shows it to you and puts a copy in your temp folder, which you can copy into " +
  "the repository if the work needs it there. `list_images` and `get_image` find and fetch images the project already has. Not for " +
  "charts, diagrams or screenshots, which code draws exactly."

const id = AttachmentId.annotate({ description: "The image's id, from generate_image or list_images." })

export const GenerateImage = Tool.make(GENERATE_IMAGE_TOOL, {
  description:
    "Generate one image from a description. It takes about half a minute, up to a few minutes, and uses the user's Antigravity quota, so " +
    "make what the task needs. The user sees the image in your thread in place of this call. It can't edit an earlier image: to change " +
    "one, describe it again with the change.",
  parameters: Schema.Struct({
    prompt: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(8000)).annotate({
      description: "What the image shows: the subject, its setting, the style, colours, composition, and any text in it (in quotes).",
    }),
    title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(100)).annotate({
      description: "A short name for it in the gallery, which also names its file.",
    }),
    aspect_ratio: Schema.optionalKey(AspectRatio.annotate({ description: "Width to height. Left out, the image model picks." })),
    attach: Schema.optionalKey(
      Schema.Boolean.annotate({
        description: "Whether it's attached to your task (default true). False keeps it in the gallery only: a draft, or one of several tries.",
      }),
    ),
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
